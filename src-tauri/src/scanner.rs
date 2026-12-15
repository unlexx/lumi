use crate::config::{load_folders, MediaType};
use crate::parser::{parse_filename, ParsedVideo};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;
use tauri::Emitter;
use walkdir::WalkDir;

#[derive(Serialize, Clone)]
pub struct VideoFile {
    pub uid: String,
    pub path: String,
    pub name: String,
    pub extension: String,
    pub parsed: ParsedVideo,
    pub tmdb: Option<TmdbInfo>,
    pub media_type: MediaType,
    pub watched: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
}

#[derive(Serialize, Clone)]
pub struct TmdbInfo {
    pub id: u32,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub backdrop_path: Option<String>,
    pub rating: Option<f64>,
    /// LUMI-31: длительность фильма (минуты, TMDB `runtime`) или
    /// средняя длительность эпизода сериала (`episode_run_time.first()`,
    /// fallback — среднее по `episode_runtime`). `None`, если TMDB не дал.
    pub runtime_minutes: Option<u32>,
}

#[derive(Serialize, Clone)]
pub struct TvShow {
    pub title: String,
    pub year: Option<u32>,
    pub seasons: Vec<Season>,
    pub tmdb: Option<TmdbInfo>,
}

#[derive(Serialize, Clone)]
pub struct Season {
    pub number: u32,
    pub episodes: Vec<Episode>,
}

#[derive(Serialize, Clone)]
pub struct Episode {
    pub uid: String,
    pub number: u32,
    pub path: String,
    pub name: String,
    pub parsed: ParsedVideo,
    pub watched: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub episode_name: Option<String>,
    pub episode_overview: Option<String>,
    pub episode_still_path: Option<String>,
    pub episode_still_local: Option<String>,
    pub episode_meta_fetched: bool,
    /// LUMI-31: длительность эпизода (минуты, TMDB `runtime`).
    pub episode_runtime: Option<u32>,
}

#[derive(Serialize)]
pub struct Library {
    pub movies: Vec<VideoFile>,
    pub tv_shows: Vec<TvShow>,
}

#[derive(Serialize)]
pub struct ContinueItem {
    pub path: String,
    pub title: String,
    pub poster_url: Option<String>,
    pub position: f64,
    pub duration: f64,
    pub progress: f64,
    pub media_type: MediaType,
}

#[tauri::command]
pub async fn scan_all(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::cache::AppState>,
) -> Result<Library, String> {
    crate::log_info!("=== scan_all started ===");
    let mut valid_folder_paths: Vec<String> = Vec::new();
    let mut found_uids: HashSet<String> = HashSet::new();
    let folders = load_folders();
    if folders.is_empty() {
        return Ok(Library {
            movies: Vec::new(),
            tv_shows: Vec::new(),
        });
    }

    let total_folders = folders.len();
    let api_key = std::env::var("TMDB_API_KEY").map_err(|_| "TMDB_API_KEY not set in .env")?;
    let proxy_url = {
        let s = state.settings();
        s.proxy_url.clone()
    };
    let client = crate::tmdb::build_client(proxy_url.as_deref()).map_err(|e| e.to_string())?;

    let video_extensions = ["mkv", "mp4", "avi", "mov", "wmv", "flv", "webm"];
    let mut new_uids: Vec<String> = Vec::new();

    // === Этап 1: сканирование файлов ===
    crate::log_info!("[scan] acquiring conn lock for stage 1");
    {
        let conn = state.conn();
        for (idx, folder) in folders.iter().enumerate() {
            let path = Path::new(&folder.path);
            if !path.exists() || !path.is_dir() {
                crate::log_info!("Skipping invalid folder: {}", folder.path);
                continue;
            }
            valid_folder_paths.push(folder.path.clone());

            app.emit(
                "scan_progress",
                serde_json::json!({
                    "current": idx + 1,
                    "total": total_folders,
                    "folder": folder.path,
                }),
            )
            .ok();

            crate::log_info!("Scanning: {} ({:?})", folder.path, folder.media_type);

            for entry in WalkDir::new(&folder.path)
                .follow_links(false)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                let file_path = entry.path();
                if !file_path.is_file() {
                    continue;
                }

                let ext_str = match file_path.extension() {
                    Some(ext) => ext.to_string_lossy().to_lowercase(),
                    None => continue,
                };
                if !video_extensions.contains(&ext_str.as_str()) {
                    continue;
                }

                let name = file_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let full_path = file_path.to_string_lossy().to_string();
                let uid = crate::cache::file_uid(&name);

                found_uids.insert(uid.clone());

                if let Some(existing) = crate::cache::find_by_uid(&conn, &uid) {
                    if existing.path != full_path {
                        let _ = crate::cache::update_path(&conn, &uid, &full_path);
                    } else if existing.missing {
                        let _ = crate::cache::clear_missing(&conn, &uid);
                    }
                    continue;
                }

                let media_type_str = match folder.media_type {
                    crate::config::MediaType::Movie => "movie",
                    crate::config::MediaType::TvShows => "tv_shows",
                };

                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let (parsed_title, parsed_year, season, episode) = match folder.media_type {
                    crate::config::MediaType::Movie => {
                        let parsed = parse_filename(&name);
                        (parsed.title, parsed.year, None, None)
                    }
                    crate::config::MediaType::TvShows => {
                        let parent_dirs: Vec<String> = file_path
                            .parent()
                            .map(|p| {
                                let mut dirs = Vec::new();
                                let mut cur = Some(p);
                                for _ in 0..2 {
                                    if let Some(d) = cur {
                                        if let Some(name) = d.file_name() {
                                            dirs.push(name.to_string_lossy().to_string());
                                        }
                                        cur = d.parent();
                                    } else {
                                        break;
                                    }
                                }
                                dirs
                            })
                            .unwrap_or_default();

                        let parent_refs: Vec<&str> =
                            parent_dirs.iter().map(|s| s.as_str()).collect();
                        let tv = crate::tv_parser::parse_tv_filename(&name, &parent_refs);
                        (tv.title, tv.year, tv.season, tv.episode)
                    }
                };

                let item = crate::cache::MediaItem {
                    uid: uid.clone(),
                    path: full_path,
                    name,
                    media_type: media_type_str.to_string(),
                    tmdb_id: None,
                    title: None,
                    original_title: None,
                    overview: None,
                    poster_path: None,
                    backdrop_path: None,
                    rating: None,
                    runtime_minutes: None,
                    release_date: None,
                    parsed_title,
                    parsed_year,
                    season,
                    episode,
                    episode_name: None,
                    episode_overview: None,
                    episode_still_path: None,
                    episode_runtime: None,
                    trailer_key: None,
                    episode_meta_fetched: false,
                    trailer_fetched: false,
                    missing: false,
                    scanned_at: now,
                    updated_at: now,
                    tmdb_attempted_at: None,
                };

                if let Err(e) = crate::cache::insert_media_item(&conn, &item) {
                    crate::log_info!("Failed to insert {}: {}", uid, e);
                    continue;
                }

                new_uids.push(uid);
            }
        }
    }
    crate::log_info!("=== New files: {} ===", new_uids.len());

    // === Этап 1.5: пометка missing ===
    {
        let conn = state.conn();
        crate::log_info!(
            "[missing] valid folders = {}, found uids = {}",
            valid_folder_paths.len(),
            found_uids.len()
        );
        match crate::cache::mark_missing_not_in(&conn, &found_uids, &valid_folder_paths) {
            Ok(n) => crate::log_info!("=== Marked {} items as missing ===", n),
            Err(e) => crate::log_info!("Failed to mark missing: {}", e),
        }
    }

    // === Этап 2: TMDB для новых фильмов ===
    let new_movies: Vec<crate::cache::MediaItem> = {
        let conn = state.conn();
        let all_items = crate::cache::get_all_media_items(&conn);
        all_items
            .into_iter()
            .filter(|i| new_uids.contains(&i.uid) && i.media_type == "movie")
            .collect()
    };

    crate::log_info!("=== TMDB lookup for {} new movies ===", new_movies.len());

    for item in &new_movies {
        match crate::tmdb::get_or_fetch(&client, &api_key, &item.parsed_title, item.parsed_year)
            .await
        {
            Ok(Some(movie)) => {
                // LUMI-31: `/search/movie` не отдаёт `runtime` — идём в `/movie/{id}`.
                // Ошибка сети не критична: сохраняем фильм без длительности.
                let runtime = match crate::tmdb::get_movie_runtime(&client, &api_key, movie.id)
                    .await
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        crate::log_info!(
                            "  → runtime fetch failed for '{}' (tmdb_id={}): {}",
                            movie.title,
                            movie.id,
                            e
                        );
                        None
                    }
                };

                let conn = state.conn();
                let _ = crate::cache::update_tmdb(
                    &conn,
                    &item.uid,
                    movie.id,
                    &movie.title,
                    movie.original_title.as_deref(),
                    movie.overview.as_deref(),
                    movie.poster_path.as_deref(),
                    movie.backdrop_path.as_deref(),
                    movie.vote_average,
                    runtime,
                    movie.release_date.as_deref(),
                );
                crate::log_info!("  → Matched: {} (runtime {:?})", movie.title, runtime);
            }
            Ok(None) => {
                crate::log_info!("  → No match for '{}'", item.parsed_title);
            }
            Err(e) => {
                crate::log_info!("  → TMDB error for '{}': {}", item.parsed_title, e);
            }
        }
    }

    // === Этап 3: TMDB для новых сериалов ===
    let new_tv: Vec<crate::cache::MediaItem> = {
        let conn = state.conn();
        let all_items = crate::cache::get_all_media_items(&conn);
        all_items
            .into_iter()
            .filter(|i| new_uids.contains(&i.uid) && i.media_type == "tv_shows")
            .collect()
    };

    use std::collections::HashMap;
    let mut tv_groups: HashMap<(String, Option<u32>), Vec<crate::cache::MediaItem>> =
        HashMap::new();
    for item in new_tv {
        let key = (item.parsed_title.to_lowercase(), item.parsed_year);
        tv_groups.entry(key).or_default().push(item);
    }

    crate::log_info!("=== TMDB lookup for {} new TV shows ===", tv_groups.len());

    for ((title, year), episodes) in tv_groups {
        match crate::tmdb::get_or_fetch_tv(&client, &api_key, &title, year).await {
            Ok(Some(tv)) => {
                // LUMI-31: `/search/tv` не отдаёт `episode_run_time` — идём в `/tv/{id}`.
                let runtime = match crate::tmdb::get_tv_runtime(&client, &api_key, tv.id).await {
                    Ok(rt) => rt,
                    Err(e) => {
                        crate::log_info!(
                            "  → tv runtime fetch failed for '{}' (tmdb_id={}): {}",
                            tv.name,
                            tv.id,
                            e
                        );
                        None
                    }
                };

                let conn = state.conn();
                for ep in &episodes {
                    let _ = crate::cache::update_tmdb(
                        &conn,
                        &ep.uid,
                        tv.id,
                        &tv.name,
                        tv.original_name.as_deref(),
                        tv.overview.as_deref(),
                        tv.poster_path.as_deref(),
                        tv.backdrop_path.as_deref(),
                        tv.vote_average,
                        runtime,
                        tv.first_air_date.as_deref(),
                    );
                }
                crate::log_info!(
                    "  → Matched TV: {} ({} episodes, runtime {:?})",
                    tv.name,
                    episodes.len(),
                    runtime
                );
            }
            Ok(None) => {
                crate::log_info!("  → No match for TV '{}'", title);
            }
            Err(e) => {
                crate::log_info!("  → TMDB error for TV '{}': {}", title, e);
            }
        }
    }

    // === Этап 3.5: retry для unmatched (LUMI-29) ===
    let retry_items: Vec<crate::cache::MediaItem> = {
        let conn = state.conn();
        crate::cache::get_unmatched_for_retry(
            &conn,
            tmdb_retry_backoff_secs(),
            TMDB_RETRY_LIMIT,
        )
    };

    if !retry_items.is_empty() {
        crate::log_info!("=== TMDB retry for {} unmatched items ===", retry_items.len());

        // Movies — поштучно
        for item in retry_items.iter().filter(|i| i.media_type == "movie") {
            match crate::tmdb::get_or_fetch(&client, &api_key, &item.parsed_title, item.parsed_year).await {
                Ok(Some(movie)) => {
                    // LUMI-31: как в основной ветке — runtime из /movie/{id}.
                    let runtime = match crate::tmdb::get_movie_runtime(&client, &api_key, movie.id).await {
                        Ok(rt) => rt,
                        Err(e) => {
                            crate::log_info!(
                                "  [retry] → runtime fetch failed (tmdb_id={}): {}",
                                movie.id, e
                            );
                            None
                        }
                    };
                    let conn = state.conn();
                    let _ = crate::cache::update_tmdb(
                        &conn,
                        &item.uid,
                        movie.id,
                        &movie.title,
                        movie.original_title.as_deref(),
                        movie.overview.as_deref(),
                        movie.poster_path.as_deref(),
                        movie.backdrop_path.as_deref(),
                        movie.vote_average,
                        runtime,
                        movie.release_date.as_deref(),
                    );
                    crate::log_info!("  [retry] → Matched: {} (runtime {:?})", movie.title, runtime);
                }
                Ok(None) => {
                    let conn = state.conn();
                    let _ = crate::cache::mark_tmdb_attempted(&conn, &item.uid);
                    crate::log_info!("  [retry] → No match for '{}'", item.parsed_title);
                }
                Err(e) => {
                    // Сеть упала — не помечаем attempted, повторим на следующем скане.
                    crate::log_info!("  [retry] → TMDB error for '{}': {}", item.parsed_title, e);
                }
            }
        }

        // TV — группируем, как в основной ветке
        let mut retry_tv_groups: HashMap<(String, Option<u32>), Vec<&crate::cache::MediaItem>> =
            HashMap::new();
        for item in retry_items.iter().filter(|i| i.media_type == "tv_shows") {
            let key = (item.parsed_title.to_lowercase(), item.parsed_year);
            retry_tv_groups.entry(key).or_default().push(item);
        }

        for ((title, year), episodes) in retry_tv_groups {
            match crate::tmdb::get_or_fetch_tv(&client, &api_key, &title, year).await {
                Ok(Some(tv)) => {
                    // LUMI-31: runtime из /tv/{id}.
                    let runtime = match crate::tmdb::get_tv_runtime(&client, &api_key, tv.id).await {
                        Ok(rt) => rt,
                        Err(e) => {
                            crate::log_info!(
                                "  [retry] → tv runtime fetch failed (tmdb_id={}): {}",
                                tv.id, e
                            );
                            None
                        }
                    };
                    let uids: Vec<String> = episodes.iter().map(|e| e.uid.clone()).collect();
                    let conn = state.conn();
                    let _ = crate::cache::update_tmdb_for_uids(
                        &conn,
                        &uids,
                        tv.id,
                        &tv.name,
                        tv.original_name.as_deref(),
                        tv.overview.as_deref(),
                        tv.poster_path.as_deref(),
                        tv.backdrop_path.as_deref(),
                        tv.vote_average,
                        runtime,
                        tv.first_air_date.as_deref(),
                    );
                    crate::log_info!(
                        "  [retry] → Matched TV: {} ({} episodes, runtime {:?})",
                        tv.name,
                        episodes.len(),
                        runtime
                    );
                }
                Ok(None) => {
                    let conn = state.conn();
                    for ep in &episodes {
                        let _ = crate::cache::mark_tmdb_attempted(&conn, &ep.uid);
                    }
                    crate::log_info!("  [retry] → No match for TV '{}'", title);
                }
                Err(e) => {
                    crate::log_info!("  [retry] → TMDB error for TV '{}': {}", title, e);
                }
            }
        }
    }
    // === Этап 4: сборка Library ===
    let conn = state.conn();
    let final_items = crate::cache::get_all_media_items(&conn);
    let library = build_library(final_items, &conn);

    Ok(library)
}

#[tauri::command]
pub fn get_continue_watching(
    paths: Vec<String>,
    state: tauri::State<'_, crate::cache::AppState>,
) -> Vec<ContinueItem> {
    let conn = state.conn();
    let in_progress = crate::cache::get_in_progress(&conn);
    let path_set: std::collections::HashSet<&str> = paths.iter().map(|s| s.as_str()).collect();

    in_progress
        .into_iter()
        .filter(|w| path_set.contains(w.file_path.as_str()))
        .map(|w| ContinueItem {
            title: extract_title_from_path(&w.file_path),
            path: w.file_path,
            poster_url: None,
            position: w.position,
            duration: w.duration,
            progress: w.position / w.duration,
            media_type: MediaType::Movie,
        })
        .collect()
}

fn extract_title_from_path(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

#[tauri::command]
pub fn set_watched_bulk(
    paths: Vec<String>,
    watched: bool,
    state: tauri::State<'_, crate::cache::AppState>,
) -> Result<(), String> {
    let conn = state.conn();
    crate::cache::set_watched_bulk(&conn, &paths, watched).map_err(|e| e.to_string())
}

fn build_library(items: Vec<crate::cache::MediaItem>, conn: &Connection) -> Library {
    let movies: Vec<VideoFile> = items
        .iter()
        .filter(|i| i.media_type == "movie" && i.tmdb_id.is_some())
        .map(|i| media_item_to_video_file(i, conn))
        .collect();

    let tv_shows = build_tv_shows(&items, conn);

    Library { movies, tv_shows }
}

fn media_item_to_video_file(item: &crate::cache::MediaItem, conn: &Connection) -> VideoFile {
    let parsed = parse_filename(&item.name);
    let tmdb = item.tmdb_id.map(|id| TmdbInfo {
        id,
        title: item.title.clone().unwrap_or_default(),
        original_title: item.original_title.clone(),
        overview: item.overview.clone(),
        poster_url: item
            .poster_path
            .as_ref()
            .map(|p| format!("https://image.tmdb.org/t/p/w500{}", p)),
        backdrop_path: item.backdrop_path.clone(),
        rating: item.rating,
        runtime_minutes: item.runtime_minutes,
    });

    let watch = crate::cache::get_watch_info(conn, &item.path);

    VideoFile {
        uid: item.uid.clone(),
        path: item.path.clone(),
        name: item.name.clone(),
        extension: item.name.rsplit('.').next().unwrap_or("").to_string(),
        parsed,
        tmdb,
        media_type: crate::config::MediaType::Movie,
        watched: watch.watched,
        position: watch.position,
        duration: watch.duration,
    }
}

fn build_tv_shows(items: &[crate::cache::MediaItem], conn: &Connection) -> Vec<TvShow> {
    use std::collections::HashMap;

    let mut groups: HashMap<(Option<u32>, String), Vec<&crate::cache::MediaItem>> = HashMap::new();

    for item in items.iter().filter(|i| i.media_type == "tv_shows") {
        if item.season.is_none() || item.episode.is_none() {
            continue;
        }
        if item.tmdb_id.is_none() {
            continue;
        }
        let key = (item.tmdb_id, item.parsed_title.to_lowercase());
        groups.entry(key).or_default().push(item);
    }

    let mut shows = Vec::new();

    for ((tmdb_id, _), episodes) in groups {
        let first = episodes[0];
        let mut seasons_map: HashMap<u32, Vec<Episode>> = HashMap::new();

        for ep in &episodes {
            let season_num = ep.season.unwrap();
            let episode_num = ep.episode.unwrap();

            let watch = crate::cache::get_watch_info(conn, &ep.path);

            let still_local = if ep.episode_still_path.is_some() {
                let tmdb = tmdb_id.unwrap();
                let path = crate::cache::episode_stills_dir()
                    .join(format!("{}_{}_{}.jpg", tmdb, season_num, episode_num));
                if path.exists() {
                    Some(path.to_string_lossy().to_string())
                } else {
                    None
                }
            } else {
                None
            };
            seasons_map.entry(season_num).or_default().push(Episode {
                uid: ep.uid.clone(),
                number: episode_num,
                path: ep.path.clone(),
                name: ep.name.clone(),
                parsed: parse_filename(&ep.name),
                watched: watch.watched,
                position: watch.position,
                duration: watch.duration,
                episode_name: ep.episode_name.clone(),
                episode_overview: ep.episode_overview.clone(),
                episode_still_path: ep.episode_still_path.clone(),
                episode_still_local: still_local,
                episode_meta_fetched: ep.episode_meta_fetched,
                episode_runtime: ep.episode_runtime,
            });
        }

        let mut seasons: Vec<Season> = seasons_map
            .into_iter()
            .map(|(number, mut episodes)| {
                episodes.sort_by_key(|e| e.number);
                Season { number, episodes }
            })
            .collect();
        seasons.sort_by_key(|s| s.number);

        let tmdb = tmdb_id.map(|id| TmdbInfo {
            id,
            title: first.title.clone().unwrap_or_default(),
            original_title: first.original_title.clone(),
            overview: first.overview.clone(),
            poster_url: first
                .poster_path
                .as_ref()
                .map(|p| format!("https://image.tmdb.org/t/p/w500{}", p)),
            backdrop_path: first.backdrop_path.clone(),
            rating: first.rating,
            // LUMI-31: `runtime_minutes` шоу-левел. Если TMDB `episode_run_time`
            // не дал — fallback на среднее по уже загруженным `episode_runtime`.
            runtime_minutes: first
                .runtime_minutes
                .or_else(|| crate::cache::avg_episode_runtime(conn, id)),
        });

        shows.push(TvShow {
            title: first
                .title
                .clone()
                .unwrap_or_else(|| first.parsed_title.clone()),
            year: first.parsed_year,
            seasons,
            tmdb,
        });
    }

    shows.sort_by(|a, b| a.title.cmp(&b.title));
    shows
}

const TMDB_RETRY_LIMIT: usize = 50;

/// Backoff между повторными попытками матчинга. По умолчанию 24 часа.
/// Для тестов: `LUMI_TMDB_RETRY_BACKOFF_SECS=0 cargo run`.
fn tmdb_retry_backoff_secs() -> i64 {
    std::env::var("LUMI_TMDB_RETRY_BACKOFF_SECS")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(24 * 60 * 60)
}

#[derive(Serialize)]
pub struct UndefinedItem {
    pub uid: String,
    pub path: String,
    pub file_name: String,
    pub display_title: String,
    pub media_type: String,
    pub year: Option<u32>,
}

#[tauri::command]
pub fn get_undefined_items(state: tauri::State<'_, crate::cache::AppState>) -> Vec<UndefinedItem> {
    let conn = state.conn();

    crate::cache::get_undefined(&conn)
        .into_iter()
        .map(|i| UndefinedItem {
            uid: i.uid,
            path: i.path,
            file_name: i.name,
            display_title: i.parsed_title,
            media_type: i.media_type,
            year: i.parsed_year,
        })
        .collect()
}