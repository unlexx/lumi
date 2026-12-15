# Lumi — handoff

Стек: Tauri 2 + Vue 3 + TS + Rust + SQLite.
Repo: https://github.com/unlexx/lumi
Docs: ARCHITECTURE.md (актуален)

## Последнее закрытое (свежее сверху)

- **feat(LUMI-32):** при старте эпизода помечать предыдущие серии просмотренными.
  `cache::previous_episode_paths(conn, current_path)` возвращает `path`'ы эпизодов
  того же шоу (тот же `tmdb_id`) с `(season, episode) < current`. В `player::play_and_track`
  (до запуска mpv) — `set_watched_bulk` + эмит `watch_status_updated` по каждому
  помеченному. Фильмы не затрагиваются. `Continue Watching` обновляется автоматически
  (те же события слушает `LibraryView`). Юнит-тесты на `previous_episode_paths`.
- **feat(LUMI-31):** длительность из TMDB + внешние рейтинги (Кинопоиск/IMDb) в DetailView.
  - `media_items`: новые колонки `runtime_minutes` (movie runtime или шоу-левел
    `episode_run_time.first()`), `episode_runtime` (runtime конкретного эпизода).
  - Новая таблица `external_ratings` (ключ `(tmdb_id, media_type)`, TTL 30 дней):
    `rating_kp`, `rating_imdb`, `series_length`, `fetched_at`, `found`.
  - Модуль `ratings.rs`: команда `ensure_external_ratings(tmdb_id, media_type)` —
    ленивый фетч при открытии `DetailView`, `GET /v1.4/movie?externalId.tmdb={tmdb_id}`,
    ответ парсится как `docs: [...]`. Ключ — `POISKKINO_API_KEY` в `.env`.
    **Без прокси** (`build_client(None)`) — сервис российский, через SOCKS5 таймаутится.
    Эмитит `external_ratings_updated`.
  - `tmdb::get_movie_runtime`, `tmdb::get_tv_runtime` — доп. `/movie/{id}` и `/tv/{id}`
    в `scan_all` при новом матче. `MatchResult.runtime_minutes`, `EpisodeMeta.runtime`.
  - UI: рейтинги TMDB/КП/IMDb в hero `DetailView` (отсутствующие скрываются),
    длительность фильма/сериала на карточке (справа в `card-year`,
    `flex justify-content: space-between`), длительность эпизода в списке
    (`S01E01 · 45 мин`). КП/IMDb на карточках библиотеки не показываются.
  - Fallback длительности сериала: TMDB `episode_run_time` → `avg_episode_runtime`
    (среднее по `episode_runtime`) → `external_ratings.series_length` (в DetailView).
- **feat(LUMI-29):** retry TMDB lookup для unmatched-записей при сканировании.
  Колонка `tmdb_attempted_at` в `media_items`. `cache::get_unmatched_for_retry(conn, backoff_secs, limit)`
  — `tmdb_id IS NULL AND missing=0 AND (tmdb_attempted_at IS NULL OR tmdb_attempted_at <= now - backoff)`,
  сортировка по `scanned_at`, лимит 50. `cache::mark_tmdb_attempted(conn, uid)` — после
  неудачного матча. В `scan_all` — «Этап 3.5» после основной ветки. Сетевая ошибка не
  помечает attempted (повторит на следующем скане). Backoff по умолчанию 24 ч,
  `LUMI_TMDB_RETRY_BACKOFF_SECS` для тестов.
- **feat(LUMI-28):** soft delete missing files on scan
- **feat(LUMI-25):** adaptive refresh rate for mpv playback
- **feat(LUMI-25b):** youtube search button in DetailView
- **LUMI-25b:** кнопка «Найти на YouTube» в DetailView. Команда
  `tmdb::get_youtube_search_url(uid)` строит запрос: локализованное `title`
  + " трейлер" (приоритет ru) → `original_title` + " trailer" → имя файла.
  Домен `www.youtube.com/results?search_query=…`, не `youtu.be`
  (это шортенер для видео, для поиска не годится). 6 юнит-тестов
  на `build_youtube_query`.
- **LUMI-25:** адаптивная частота обновления под fps видео. `display.rs`
  (Win32 GDI: EnumDisplaySettingsW/ChangeDisplaySettingsExW + CDS_FULLSCREEN),
  `DisplayGuard` — RAII-возврат режима при drop + `restore_saved_mode()`
  из `exit_app` на случай `app.exit`/kill. FPS определяется через `ffprobe`
  (`r_frame_rate`), 23.976→23, 29.97→30, 59.94→60. `find_ffprobe()` ищет
  бинарь в PATH, рядом с mpv и в стандартных путях. Ошибки WinAPI/ffprobe
  только логируются — воспроизведение продолжается на текущей частоте.
- **LUMI-26a:** backdrop на DetailView. Колонка `backdrop_path` в `media_items`,
  пишется при авто- и ручном матче. `get_backdrop` качает `w1280` через прокси,
  кэширует в `posters/backdrops/{tmdb_id}.jpg`, отдаётся через `convertFileSrc`.
  Используется как размытый фон hero вместо постера (fallback на постер).
  Качество и blur-параметры — LUMI-26b.
- **LUMI-24:** трейлеры в DetailView. Кнопка «▶ Трейлер» со спиннером → thumbnail.
  Lazy-фетч при открытии DetailView: два запроса к TMDB `/videos`
  (`ru-RU` + `en-US`), merge, приоритет ru → en → любой YouTube,
  Trailer > Teaser, official > не-official. Кэш в `media_items`
  (`trailer_key`, `trailer_fetched`), thumbnail —
  `posters/trailers/{movie|tv}_{tmdb_id}.jpg` через прокси.
  Открытие — `tauri-plugin-opener` (`openUrl` на `https://youtu.be/{key}`).
- **LUMI-14a:** `AppSettings` (`settings.json`), portable mode через `portable.flag` → `<exe_dir>/lumi-data/`. Команды `get_settings` / `update_settings` / `exit_app` / `is_player_active`. `ConfirmDialog.vue` + модалка выхода по Escape. RAII-сессии для `player_active` и `mpv_child`, mpv не остаётся висеть при выходе.
- **LUMI-14b:** configurable player path. `mpv::launch` принимает `player_path`, читает из `AppState`. `None` → `mpv` из PATH.
- **LUMI-14c:** configurable SOCKS5 proxy. `proxy_url: Option<String>` (`socks5h://host:port`), UI — input `host:port`. `build_client(Option<&str>)`, `None` → без прокси. Обновление без перезапуска.
- **LUMI-18:** эпизоды в DetailView теперь с превью-кадром (still) и названием из TMDB.
  Lazy-фетч батчами по 4 при открытии DetailView. Кэш в `media_items` + `posters/episodes/`.
- **LUMI-17:** DetailView (полноэкранная страница) заменил `MovieModal` / `ShowModal`.
  `App.vue` — тонкая оболочка: `library` | `settings` | `detail`.
- **LUMI-23:** singleton SQLite через `AppState { Mutex<Connection> }`.
  Lock берётся только в синхронных блоках, никогда не держится через `.await`.
- **LUMI-22:** сезон из имени родительской папки (`Season N`, `Сезон N`, `N сезон`, `SN`).
  Файл выигрывает, папка — только fallback для сезона.
- **LUMI-21f:** `apply_tmdb_match` принимает `uids: Vec<String>`,
  матч сериала обновляет все эпизоды. Закрыт fallback на legacy `save_manual_match`.
- **LUMI-21b:** Vue-рефакторинг завершён — `ContextMenu`, `MatchModal`,
  `MovieModal`, `ShowModal`, `LibraryView` вынесены, `App.vue` тонкий.

## Текущая задача

(нет)

## Соглашения

- title + description для gitHub issue (на русском), потом код.
- Коммиты: `feat(LUMI-XX): ...`, `fix: ...`, `refactor: ...`.
- Критерии приёмки — на русском.
- Перед крупной задачей — скидываю актуальные файлы, не полагаюсь на память чата.

## Известные ограничения

- `Blade Runner 2049` парсится как `Blade Runner` + 2049 → неверный TMDB-матч.
- `uid = xxh64(file_name)` — дубли файлов с одинаковым именем в разных папках
  коллизят, второй молча пропускается.
- Proxy URL, путь к mpv и data dir захардкожены (**LUMI-14 их чинит**).
- Миграции схемы нет — при изменениях `media_items` нужно стирать `cache.db` (только для предрелизных версий).
- Трейлеры открываются во внешнем браузере, не внутри приложения.
  Встроенный плеер (iframe) не поддерживается на Tauri без ломания CSP и autoplay;
  mpv + yt-dlp — в wishlist, может ломаться при обновлениях YouTube.
- Для сериалов `trailer_key` хранится только в `media_items` первого эпизода
  первого сезона (трейлер шоу-левел лежит в одной записи). При желании —
  расширить до батча по всем эпизодам шоу, как `apply_tmdb_match` для tv.
- Backdrop грузится в фиксированном качестве `w1280`. Настройка `hi|medium|low`
  и тюнинг blur/градиента — LUMI-26b.
- TMDB-данные (title, overview, poster_path, backdrop_path, trailer_key, runtime_minutes)
  дублируются во всех эпизодах сериала. Архитектурный долг — нормализация
  в отдельную таблицу `tmdb_entries` (см. ARCHITECTURE.md → Architectural debt).
  `external_ratings` (LUMI-31) уже нормализована по `(tmdb_id, media_type)`.
- **LUMI-31:** TMDB `episode_run_time` для `/tv/{id}` часто пуст (новые/нестандартные шоу).
  Длительность сериала на карточке появляется только после первого открытия
  `DetailView` (там грузится `episode_runtime`) + пере-скана (↻) — `avg_episode_runtime`
  считает среднее по уже сохранённым. Идея LUMI-33: в `scan_all` при пустом
  `episode_run_time` сходить в `/tv/{id}/season/1/episode/1` за `runtime`.
- **LUMI-31:** `ratings::ensure_external_ratings` ходит в poiskkino.dev **без прокси**
  (сервис российский, через SOCKS5 для TMDB таймаутится). Ключ — `POISKKINO_API_KEY`
  в `.env`. Лимит бесплатного demo-тарифа — 200 запросов/день; при 10–15 тайтлах
  и ежемесячном обновлении хватает с запасом. При ошибке сети/прокси/лимита
  возвращает то, что есть в кэше, `fetched_at` не обновляет — попробует на
  следующем открытии.
- **LUMI-29 / merge:** если merge затрагивает одновременно `cache.rs` и `scanner.rs`
  (и там и там меняется схема / сигнатуры), легко потерять кусок при разрешении
  конфликтов. После merge — `cargo check` обязателен. Инцидент при влитии LUMI-29
  в master без `cache.rs` (потеря `tmdb_attempted_at`, `get_unmatched_for_retry`,
  `mark_tmdb_attempted`) стоил ручного восстановления. В LUMI-31 то же самое
  могло случиться с сигнатурами `update_tmdb` / `update_tmdb_for_uids`
  (добавился `runtime_minutes`) — проверять все call-site'ы в retry-секции тоже.