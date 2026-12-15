## Key concepts

### media_items (SQLite)

Every scanned file is stored, **matched or not**. Primary key = `uid` (xxhash of file name).

| Column | Description |
| :--- | :--- |
| `uid` | xxhash64(file_name) |
| `path`, `name` | full path + file name |
| `media_type` | "movie" \| "tv_shows" |
| `tmdb_id` | NULL if not matched |
| `title`, `original_title`, `overview`, `poster_path`, `backdrop_path`, `rating`, `release_date` | TMDB data |
| `runtime_minutes` | minutes — TMDB `runtime` for movies; `episode_run_time.first()` (fallback — avg of `episode_runtime`) for TV. NULL if unknown (LUMI-31) |
| `parsed_title`, `parsed_year` | from filename parser |
| `season`, `episode` | for TV shows |
| `episode_name`, `episode_overview`, `episode_still_path` | TMDB episode metadata (lazy) |
| `episode_runtime` | minutes — TMDB `runtime` for TV episode (LUMI-31) |
| `episode_meta_fetched` | 0/1 — whether episode metadata was fetched |
| `trailer_key` | YouTube key выбранного трейлера (NULL если нет) |
| `trailer_fetched` | 0/1 — ходили ли за трейлером в TMDB |
| `missing` | 0/1 — soft-deleted (LUMI-28) |
| `tmdb_attempted_at` | unix timestamp последней неудачной попытки TMDB-матча; NULL — не пробовали (LUMI-29) |
| `scanned_at`, `updated_at` | unix timestamps |

**Schema changes require wiping `cache.db`** — no migration path (только для предрелизных версий). Defensive `ALTER TABLE` есть в `ensure_media_item_columns`, но штатно схема не мигрируется.

### watch_status (SQLite)

Keyed by `file_path` (not uid). Tracks playback progress.

- `watched` = 1 when `position / duration >= 0.95`
- `position`, `duration` — saved during mpv playback via IPC
- `set_watched_bulk(paths, watched)` — manual toggle (и используется в LUMI-32 для авто-пометки предыдущих серий)

### TMDB integration

- Proxy: configurable via AppSettings.proxy_url (Option<String> в формате socks5h://host:port)
- All requests need VPN/SOCKS5
- `.env` with `TMDB_API_KEY` in working directory
- Posters: cached to disk, served via `convertFileSrc()`
- Manual match: `apply_tmdb_match(tmdb_id, media_type, uids: Vec<String>)` — updates `media_items` for all uids in a batch
- **Episode metadata:** name / overview / still_path / runtime fetched lazily on first `DetailView` open (batch of 4 parallel); cached in `media_items` (`episode_name`, `episode_overview`, `episode_still_path`, `episode_runtime`), previews in `cache/posters/episodes/`. `EpisodeMeta.runtime` возвращается сразу — фронт показывает длительность эпизода без перезагрузки библиотеки.
- **Runtime:** фильмы — `GET /movie/{id}` (в `scan_all` при новом матче + в `apply_tmdb_match`); сериалы — `GET /tv/{id}` → `episode_run_time.first()`. `/search/movie` и `/search/tv` поле длительности не отдают, поэтому доп. запрос на каждый новый тайтл. Сохраняется в `media_items.runtime_minutes`. Fallback для сериалов — `cache::avg_episode_runtime` (среднее по `episode_runtime`).
- **Trailers:** `fetch_trailer(tmdb_id, media_type, uid)` — два запроса к `/videos` (`ru-RU` + `en-US`), merge с дедупом по key. Приоритет выбора: `ru` → `en` → любой YouTube; внутри локали — `Trailer > Teaser > прочее`, official > не-official. Результат кэшируется в `media_items` (`trailer_key`, `trailer_fetched`). Ленивый фетч при открытии DetailView — по аналогии с episode metadata. При `trailer_key = NULL` и `trailer_fetched = 1` кнопка в UI скрыта.
- **Trailer thumbnails:** `get_trailer_thumbnail(tmdb_id, media_type, uid)` — читает `trailer_key` из БД, качает `img.youtube.com/vi/{key}/hqdefault.jpg` через тот же proxy, что и постеры, кэширует в `posters/trailers/{movie|tv}_{tmdb_id}.jpg`, отдаёт путь для `convertFileSrc`.
- **Open в браузере:** клик по кнопке → `openUrl('https://youtube.com/{key}')` через `tauri-plugin-opener`. Встроенный плеер и yt-dlp — вне скоупа.
- **Backdrops:** `get_backdrop(tmdb_id, backdrop_path)` — качает `w1280` через тот же proxy, кэширует в `posters/backdrops/{tmdb_id}.jpg`, отдаёт путь для `convertFileSrc`. Шоу-левел: у сериалов одна подложка на тайтл. `backdrop_path` пишется в `media_items` при авто- и ручном матче. Настройка качества и blur-параметры — LUMI-26b.
- **YouTube search button (LUMI-25b):** `get_youtube_search_url(uid)` строит запрос `title трейлер` (ru-приоритет) → `original_title trailer` → имя файла. `www.youtube.com/results?search_query=…`, не `youtu.be`.
- **Unmatched retry (LUMI-29):** в `scan_all` — фаза «Этап 3.5» после основной. `cache::get_unmatched_for_retry(conn, backoff_secs, limit)` выбирает `tmdb_id IS NULL AND missing=0 AND (tmdb_attempted_at IS NULL OR tmdb_attempted_at <= now - backoff)`. При неудаче — `cache::mark_tmdb_attempted(conn, uid)`. Backoff по умолчанию 24 ч, настраивается `LUMI_TMDB_RETRY_BACKOFF_SECS`. В retry-секции тоже идёт доп. запрос за runtime (как в основной ветке LUMI-31).

### External ratings (poiskkino.dev)

LUMI-31: рейтинги Кинопоиска / IMDb + fallback средней длительности сериала.

- Ключ: `POISKKINO_API_KEY` в `.env`. **Прокси не используется** — сервис российский, через SOCKS5 для TMDB запросы таймаутятся. `ratings.rs` строит клиент через `tmdb::build_client(None)`.
- Таблица `external_ratings`, ключ `(tmdb_id, media_type)`, **не `uid` файла** — рейтинги шоу-левел, не дублируются по эпизодам:
  - `rating_kp REAL` — `rating.kp` из ответа
  - `rating_imdb REAL` — `rating.imdb`
  - `series_length INTEGER` — `seriesLength` (средняя длительность эпизода, только для `media_type='tv'`)
  - `fetched_at INTEGER` — unix timestamp последнего запроса
  - `found INTEGER` — 1 если найден, 0 если нет (повторно не раньше чем через 30 дней)
- Команда `ratings::ensure_external_ratings(tmdb_id, media_type)` — ленивый фетч при открытии `DetailView`:
  - читает `external_ratings`; если `now - fetched_at < 30*86400` — возвращает из кэша, в сеть не идёт;
  - иначе `GET /v1.4/movie?externalId.tmdb={tmdb_id}` (фильтр по TMDB ID, ответ — массив `docs`);
  - сохраняет, эмитит `external_ratings_updated`;
  - ошибки сети/прокси/лимита только логируются, `fetched_at` не обновляется (попробует на следующем открытии), `DetailView` показывает то, что есть (или только TMDB-рейтинг).
- UI: `DetailView` — три рейтинга (TMDB / КП / IMDb), отсутствующие скрываются; `ShowCard`/`MovieCard` — только TMDB (КП/IMDb на карточках не показываются). Fallback длительности сериала в `DetailView` — `external_ratings.series_length`, если TMDB `runtime_minutes` пуст.
- Лимиты: бесплатный demo-тариф — 200 запросов/день. При 10–15 тайтлах и ежемесячном обновлении — с запасом. При росте библиотеки — платный тариф.
- Известное ограничение: `EpisodeMeta.runtime` для фильма не применимо; для сериалов `episode_run_time` в TMDB часто пуст — поэтому цепочка fallback'ов (см. ниже).

### Длительность

- **Фильмы:** TMDB `runtime` (минуты), при матче: `scan_all` делает доп. `GET /movie/{id}`, `apply_tmdb_match` уже запрашивает `/movie/{id}` (runtime берётся из того же ответа). Сохраняется в `media_items.runtime_minutes`.
- **Эпизоды:** TMDB `runtime` (минуты) в `fetch_episode_meta` → `media_items.episode_runtime` + `EpisodeMeta.runtime`. Фронт показывает длительность эпизода сразу, без перезагрузки библиотеки.
- **Сериалы (шоу-левел):** fallback-цепочка:
  1. `media_items.runtime_minutes` = `episode_run_time.first()` из `/tv/{id}` (при матче).
  2. Среднее по уже загруженным `episode_runtime` (`cache::avg_episode_runtime(conn, tmdb_id)`).
  3. `external_ratings.series_length` из poiskkino.dev (в `DetailView`).
- **На карточках:** фильм — `media_items.runtime_minutes`; сериал — `TvShow.tmdb.runtime_minutes` (уже с fallback на `avg_episode_runtime` при сборке Library). В `MovieCard` / `ShowCard` длительность выровнена по правому краю `card-year` (flex `justify-content: space-between`).
- **Замечание:** длительность сериала на карточке в библиотеке появляется после первого открытия `DetailView` (там грузится `episode_runtime`) + пере-скана (↻). Если нужно сразу после скана — идея LUMI-33 (в `scan_all` при пустом `episode_run_time` сходить в `/tv/{id}/season/1/episode/1`).

### mpv playback

- Launched with `--input-ipc-server=\\.\pipe\mpvsocket --fullscreen --keep-open=no --idle=no`
- Player binary: configurable via AppSettings.player_path, fallback — mpv из PATH
- Rust polls `time-pos` and `duration` every 2s while mpv alive
- On exit: `mark_watched` saved, `watch_status_updated` event emitted
- Resume: `play_video(path, start_position)` → `mpv --start=<sec>`
- Child-процесс хранится в `AppState.mpv_child`, при выходе приложения гарантированно убивается.
- **LUMI-32:** в `play_and_track` (до запуска mpv) вызывается `cache::previous_episode_paths(conn, file_path)` — возвращает `path`'ы эпизодов того же шоу с `(season, episode) < current`. Они помечаются `watched=1` через `set_watched_bulk`, на каждый эмитится `watch_status_updated`. `LibraryView` обновляет UI локально. Фильмы не затрагиваются (в `previous_episode_paths` проверка `media_type == "tv_shows"`). Пометка идёт до запуска mpv — осознанно: пользователь явно кликнул «смотреть серию N».

### SQLite connection

Singleton `Mutex<Connection>` + `Mutex<AppSettings>` + `AtomicBool player_active` + `Mutex<Option<Child>> mpv_child` в `AppState`, registered via `tauri::Builder::manage()`.
Lock acquired per sync block, **never held across `.await`** (LUMI-23).

## Tauri commands

| Command | Purpose |
| :--- | :--- |
| `scanner::scan_all` | scan all folders; TMDB match new files (movie + tv, runtime via `/movie/{id}` and `/tv/{id}`); retry unmatched (LUMI-29); return Library |
| `scanner::get_continue_watching` | return in-progress items |
| `scanner::set_watched_bulk` | manual watched toggle |
| `scanner::get_undefined_items` | unmatched files |
| `tmdb::get_poster` | download/cache poster by tmdb_id |
| `tmdb::search_tmdb_manual` | manual search |
| `tmdb::apply_tmdb_match` | apply manual match to list of uids (returns `runtime_minutes` from the same `/movie/{id}` or `/tv/{id}` response) |
| `tmdb::fetch_poster_preview` | base64 poster for match modal |
| `tmdb::fetch_episode_meta` | fetch episode name/overview/still_path/runtime (LUMI-18 + LUMI-31) |
| `tmdb::get_episode_still` | download/cache episode preview (LUMI-18) |
| `tmdb::fetch_trailer` | fetch/pick trailer key, cache in media_items (LUMI-24) |
| `tmdb::get_trailer_thumbnail` | download/cache YouTube thumbnail (LUMI-24) |
| `tmdb::get_backdrop` | download/cache backdrop by tmdb_id (LUMI-26a) |
| `tmdb::get_youtube_search_url` | YouTube search URL from `media_items.title` / `original_title` / `name` (LUMI-25b) |
| `ratings::ensure_external_ratings` | lazy-fetch Кинопоиск/IMDb ratings + series_length from poiskkino.dev by TMDB ID; 30-day TTL; emits `external_ratings_updated` (LUMI-31) |
| `player::play_video` | launch mpv with optional start; marks previous episodes watched (LUMI-32) |
| `player::toggle_fullscreen` | F11 |
| `config::get_folders` / `add_folder` / `remove_folder` | folder management |
| `settings::get_settings` / `update_settings` | player_path, proxy_url |
| `exit_app` / `is_player_active` / `toggle_fullscreen` | app lifecycle |

## Backlog

LUMI-26b: настройка качества backdrop (`hi|medium|low`) и тюнинг blur/градиента на DetailView.
LUMI-27: галерея backdrop'ов в DetailView. Показывать список backdrop'ов из TMDB /images, давать листать ←/→ или свайпом, лениво грузить выбранный, запоминать выбор в media_backdrops.selected. Кэш — posters/backdrops/{tmdb_id}/{hash}.jpg.
LUMI-33 (идея): длительность сериала на карточке сразу после скана без открытия DetailView — в `scan_all` для нового сериала с пустым `episode_run_time` сходить в `/tv/{id}/season/1/episode/1` за `runtime`. +1 запрос на шоу.

### Next

### Low priority (wishlist)

- Audio track / subtitle selection before playback
- Parallel poster loading
- Dynamic context menu positioning
- Episode overview with spoiler toggle
- Кнопка „Проверить соединение“ для прокси

### Architectural debt

- Нормализация `media_items`: вынести TMDB-данные в отдельную таблицу `tmdb_entries` (один ряд на тайтл), оставить в `media_items` только файловые атрибуты и `tmdb_id` как FK. Сейчас одни и те же `title`/`overview`/`poster_path`/`backdrop_path`/`trailer_key`/`runtime_minutes` дублируются во всех эпизодах сериала. `external_ratings` (LUMI-31) уже нормализована — по `(tmdb_id, media_type)`, не по `uid`.

### Post-release

- Android build
- Bluetooth remote support
- Audio SPDIF / WASAPI exclusive config

## History

### Foundation (LUMI-1 — LUMI-6)

- **LUMI-1:** Tauri 2 + Vue 3 + TypeScript scaffold
- **LUMI-2:** video folder scanner (`walkdir`, extension filter)
- **LUMI-3:** movie filename parser (title, year, resolution, source, codec)
- **LUMI-4:** TMDB integration via SOCKS5 proxy, SQLite cache for metadata
- **LUMI-5:** local poster cache (`%LOCALAPPDATA%`), `convertFileSrc`
- **LUMI-6:** poster grid UI, movie details modal, system player

### Playback & tracking (LUMI-7 — LUMI-13)

- **LUMI-7:** TV filename parser (`SxxExx`), grouping into `TvShow` / `Season` / `Episode`
- **LUMI-8:** folder config (`folders.json`) with `movie` / `tv_shows` types, settings UI
- **LUMI-9:** TMDB metadata for TV shows (`/search/tv`), separate cache table
- **LUMI-10:** auto-scan on startup, progress events (`scan_progress`)
- **LUMI-11:** incremental file scanning (skip existing)
- **LUMI-12:** mpv integration with IPC (`\\.\pipe\mpvsocket`), watch tracking (`watch_status`), auto-mark watched at 95%
- **LUMI-13:** "Continue Watching" section with resume from saved position
- **LUMI-25:** adaptive refresh rate for mpv playback. `display.rs` (Win32 GDI), `DisplayGuard` RAII, `ffprobe` для fps, `SUPPORTED_REFRESH_RATES` (23/24/25/30/50/60). `CDS_FULLSCREEN` — режим не пишется в реестр. `restore_saved_mode()` в `exit_app`.

### Library management (LUMI-14 — LUMI-19)

- **LUMI-14:** player path, proxy, portable mode settings (`AppSettings`, `settings.json`, `portable.flag` → `<exe_dir>/lumi-data/`)
- **LUMI-15:** watch progress on all cards, episode counts for TV shows
- **LUMI-16:** context menu ("⋮") on cards: play, resume, mark watched, match
- **LUMI-17:** full-page DetailView replaces movie/show modals
- **LUMI-18:** episode thumbnails + names from TMDB, lazy batch fetch (4 parallel)
- **LUMI-19:** manual TMDB matching modal (search + apply)

### Data architecture (LUMI-20 — LUMI-28)

- **LUMI-20:** `media_items` table with UID (xxhash of filename), stores **all** scanned files including unmatched
- **LUMI-21a–f:** "Undefined" section, Vue refactoring, manual match via `save_manual_match_to_item`, uid in `VideoFile`, legacy tables removed, `apply_tmdb_match(uids: Vec<String>)`
- **LUMI-22:** detect season from parent folder name (`Season N`, `Сезон N`, `N сезон`, `SN`)
- **LUMI-23:** singleton SQLite connection via `tauri::State`, lock per sync block
- **LUMI-24:** трейлеры в DetailView. Кнопка «▶ Трейлер» со спиннером → thumbnail. Lazy-фетч, ru → en → любой YouTube, внутри локали Trailer > Teaser. Кэш в `media_items`, thumbnail — в `posters/trailers/{movie|tv}_{tmdb_id}.jpg` через прокси. Открытие — `tauri-plugin-opener`.
- **LUMI-25b:** кнопка «Найти на YouTube» в DetailView. `get_youtube_search_url(uid)` строит запрос: локализованное `title` + " трейлер" (ru-приоритет) → `original_title` + " trailer" → имя файла. 6 юнит-тестов на `build_youtube_query`.
- **LUMI-26a:** backdrop на DetailView. Колонка `backdrop_path` в `media_items`, `get_backdrop` качает `w1280` через прокси, кэш `posters/backdrops/{tmdb_id}.jpg`, `convertFileSrc`. Размытый фон hero с fallback на постер.
- **LUMI-28:** soft delete missing files on scan. Колонка `missing` (0/1). `mark_missing_not_in(found_uids, valid_folders)` помечает только записи под валидными папками, отсутствующие в `found_uids`. `mark_missing` / `clear_missing` / `update_path` (снимает missing при перемещении). Защита от отмонтированных сетевых дисков: если папка недоступна (`is_dir() = false`) — её содержимое не трогается.

### Post-LUMI-28 (LUMI-29 — LUMI-32)

- **LUMI-29:** retry TMDB lookup для unmatched-записей при сканировании. Колонка `tmdb_attempted_at` в `media_items`. `cache::get_unmatched_for_retry(conn, backoff_secs, limit)` — `tmdb_id IS NULL AND missing=0 AND (tmdb_attempted_at IS NULL OR tmdb_attempted_at <= cutoff)`, сортировка по `scanned_at`, лимит 50. `cache::mark_tmdb_attempted(conn, uid)` — после неудачного матча. В `scan_all` — «Этап 3.5» после основной: для каждого unmatched-фильма пробует `get_or_fetch`, TV группирует как в основной ветке. Сетевая ошибка (`Err`) не помечает attempted (повторит на следующем скане). Backoff по умолчанию 24 ч, `LUMI_TMDB_RETRY_BACKOFF_SECS` для тестов.
- **LUMI-31:** длительность из TMDB + внешние рейтинги (Кинопоиск/IMDb) в `DetailView`. Новые колонки `media_items.runtime_minutes` / `episode_runtime`, таблица `external_ratings` (ключ `(tmdb_id, media_type)`, TTL 30 дней), модуль `ratings.rs` с `ensure_external_ratings`. `tmdb::get_movie_runtime` / `get_tv_runtime` для `scan_all` (доп. `/movie/{id}` и `/tv/{id}` на новый тайтл). `MatchResult.runtime_minutes`, `EpisodeMeta.runtime`. `fetch_episode_meta` сохраняет `episode_runtime`. UI: рейтинги TMDB/КП/IMDb в hero `DetailView` (отсутствующие скрываются), длительность на карточках (справа в `card-year`, `flex justify-content: space-between`), длительность эпизода в списке (`S01E01 · 45 мин`). Fallback длительности сериала: TMDB `episode_run_time` → `avg_episode_runtime` (среднее по `episode_runtime`) → `external_ratings.series_length`. `poiskkino.dev` — без прокси (`build_client(None)`), ключ `POISKKINO_API_KEY`.
- **LUMI-32:** при старте эпизода — предыдущие серии считаются просмотренными. `cache::previous_episode_paths(conn, current_path)` возвращает `path`'ы эпизодов того же шоу (тот же `tmdb_id`) с `(season, episode) < current`. В `player::play_and_track` (до запуска mpv) — `set_watched_bulk` + эмит `watch_status_updated` по каждому помеченному. Фильмы не затрагиваются. `Continue Watching` обновляется автоматически (те же события слушает `LibraryView`).

## Known issues

- LUMI-25: переключение частоты работает только на **primary** дисплее
  (`PCWSTR::null()`). Если проектор — вторичный экран (extend), частота
  переключится на ноутбуке. Фикс — перебирать `EnumDisplayDevicesW` и
  применять режим на нужный `\\.\DISPLAYn` (см. обсуждение в LUMI-25).
- `ffprobe` — внешний бинарник. В `find_ffprobe()` есть fallback на папку
  mpv и стандартные пути, но на чистой машине его всё равно нужно
  положить руками. Долгосрочно — mpv IPC `container-fps`.
- `Blade Runner 2049` parsed as `Blade Runner` + year 2049 → wrong TMDB match
- `uid = xxh64(file_name)` — duplicates with the same name in different folders collide; second occurrence silently skipped
- Windows-only пайп mpv (`\\.\pipe\mpvsocket`). Для macOS/Linux — `cfg(target_os)`.
- WebView2 + Escape выбивает из fullscreen в Library при открытии ConfirmDialog. В Settings — не выбивает. Отложено.
- LUMI-31: TMDB `episode_run_time` для `/tv/{id}` часто пуст (новые/нестандартные шоу). Длительность сериала на карточке появляется только после первого открытия `DetailView` (там грузится `episode_runtime`) + пере-скана (`avg_episode_runtime`). См. идею LUMI-33.
- LUMI-31: `ratings::ensure_external_ratings` при ошибке сети/прокси/лимита возвращает то, что есть в кэше, и не обновляет `fetched_at` — попробует на следующем открытии. `DetailView` показывает только TMDB-рейтинг. Не падает.
- LUMI-29: если merge затрагивает одновременно `cache.rs` и `scanner.rs` (и там и там меняется схема / сигнатуры), легко потерять кусок при разрешении конфликтов. После merge — `cargo check` обязателен. Инцидент при влитии LUMI-29 в master без `cache.rs` (потеря `tmdb_attempted_at`, `get_unmatched_for_retry`, `mark_tmdb_attempted`) стоил ручного восстановления.

## Conventions

- **Rust:** modules in `src-tauri/src/`, log via `crate::log_info!`
- **Vue:** `<script setup lang="ts">`, types from `@/types`
- **CSS:** global in `App.vue` for layout, `scoped` in components
- **Commits:** `feat:`, `fix:`, `refactor:` prefixes
- **Branches:** `feature/LUMI-XX`, `fix/...`

## Commit conventions

Format: `<type>: <description>` or `<type>(LUMI-XX): <description>`

Types:

- `feat:` — new feature
- `fix:` — bug fix
- `refactor:` — restructuring without behavior change
- `chore:` — build, deps, config
- `docs:` — documentation

Examples:

- `feat(LUMI-20): persistent media_items table with UID`
- `fix: modal closes on text selection release outside`
- `refactor: extract MovieCard and ShowCard`

## Workflow

For every new task:
1. Create a GitHub issue with title and description.
2. Branch: `feature/LUMI-XX` or `fix/...`.
3. Commit with conventional format.
4. Pull request to `master`.

When starting a task, ask the assistant for the issue title and description first.