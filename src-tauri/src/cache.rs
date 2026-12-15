use crate::settings::AppSettings;
use directories::ProjectDirs;
use rusqlite::{Connection, OptionalExtension, Result as SqlResult};
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub struct AppState {
    pub conn: Mutex<Connection>,
    settings: Mutex<AppSettings>,
    pub player_active: AtomicBool,
    pub mpv_child: Mutex<Option<Child>>,
}

static PORTABLE: OnceLock<bool> = OnceLock::new();

pub fn set_portable(v: bool) {
    let _ = PORTABLE.set(v);
}

pub fn is_portable() -> bool {
    *PORTABLE.get().unwrap_or(&false)
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

fn portable_root() -> PathBuf {
    exe_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("lumi-data")
}

impl AppState {
    pub fn init() -> SqlResult<Self> {
        let conn = init_db()?;
        let settings = crate::settings::load_settings();
        Ok(Self {
            conn: Mutex::new(conn),
            settings: Mutex::new(settings),
            player_active: AtomicBool::new(false),
            mpv_child: Mutex::new(None),
        })
    }

    pub fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("SQLite mutex poisoned")
    }

    pub fn settings(&self) -> std::sync::MutexGuard<'_, AppSettings> {
        self.settings.lock().expect("settings mutex poisoned")
    }

    pub fn set_player_active(&self, v: bool) {
        self.player_active.store(v, Ordering::SeqCst);
    }

    pub fn is_player_active(&self) -> bool {
        self.player_active.load(Ordering::SeqCst)
    }

    pub fn set_mpv_child(&self, child: Child) {
        let mut guard = self.mpv_child.lock().expect("mpv_child mutex poisoned");
        if let Some(mut old) = guard.take() {
            let _ = old.kill();
        }
        *guard = Some(child);
    }

    pub fn take_mpv_child(&self) -> Option<Child> {
        self.mpv_child
            .lock()
            .expect("mpv_child mutex poisoned")
            .take()
    }
}

pub fn config_root() -> PathBuf {
    if is_portable() {
        let dir = portable_root();
        std::fs::create_dir_all(&dir).ok();
        dir
    } else {
        project_dirs().config_dir().to_path_buf()
    }
}

pub fn data_root() -> PathBuf {
    if is_portable() {
        let dir = portable_root();
        std::fs::create_dir_all(&dir).ok();
        dir
    } else {
        let dir = project_dirs().data_dir().to_path_buf();
        std::fs::create_dir_all(&dir).ok();
        dir
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct MediaItem {
    pub uid: String,
    pub path: String,
    pub name: String,
    pub media_type: String,
    pub tmdb_id: Option<u32>,
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub rating: Option<f64>,
    /// LUMI-31: длительность фильма (минуты, TMDB `runtime`) либо
    /// средняя длительность эпизода сериала (TMDB `episode_run_time.first()`).
    pub runtime_minutes: Option<u32>,
    pub release_date: Option<String>,
    pub parsed_title: String,
    pub parsed_year: Option<u32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub episode_name: Option<String>,
    pub episode_overview: Option<String>,
    pub episode_still_path: Option<String>,
    /// LUMI-31: длительность конкретного эпизода (минуты, TMDB `runtime`).
    pub episode_runtime: Option<u32>,
    pub episode_meta_fetched: bool,
    pub trailer_key: Option<String>,
    pub trailer_fetched: bool,
    pub missing: bool,
    pub scanned_at: i64,
    pub updated_at: i64,
    /// LUMI-29: unix timestamp последней неудачной попытки TMDB-матча
    /// (только для записей с `tmdb_id IS NULL`). NULL — ещё не пробовали.
    pub tmdb_attempted_at: Option<i64>,
}

/// LUMI-31: внешние рейтинги и fallback длительности сериала.
#[derive(Debug, Clone)]
pub struct ExternalRatings {
    pub tmdb_id: u32,
    pub media_type: String,
    pub rating_kp: Option<f64>,
    pub rating_imdb: Option<f64>,
    pub series_length: Option<u32>,
    pub fetched_at: i64,
    pub found: bool,
}

#[derive(Debug, Clone)]
pub struct WatchStatus {
    pub file_path: String,
    pub position: f64,
    pub duration: f64,
}

#[derive(Debug, Clone, Default)]
pub struct WatchInfo {
    pub watched: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
}

pub fn file_uid(name: &str) -> String {
    use xxhash_rust::xxh64::xxh64;
    format!("{:016x}", xxh64(name.as_bytes(), 0))
}

pub fn project_dirs() -> ProjectDirs {
    ProjectDirs::from("dev", "unlexx", "lumi").expect("Не удалось определить директории проекта")
}

pub fn db_path() -> PathBuf {
    let dir = data_root();
    std::fs::create_dir_all(&dir).ok();
    dir.join("cache.db")
}

pub fn posters_dir() -> PathBuf {
    let base = if is_portable() {
        data_root()
    } else {
        let cache_dir = project_dirs().cache_dir().to_path_buf();
        std::fs::create_dir_all(&cache_dir).ok();
        cache_dir
    };
    let posters = base.join("posters");
    std::fs::create_dir_all(&posters).ok();
    posters
}

pub fn backdrops_dir() -> PathBuf {
    let dir = posters_dir().join("backdrops");
    std::fs::create_dir_all(&dir).ok();
    dir
}

pub fn episode_stills_dir() -> PathBuf {
    let dir = posters_dir().join("episodes");
    std::fs::create_dir_all(&dir).ok();
    dir
}

pub fn trailers_dir() -> PathBuf {
    let dir = posters_dir().join("trailers");
    std::fs::create_dir_all(&dir).ok();
    dir
}

pub fn init_db() -> SqlResult<Connection> {
    let conn = Connection::open(db_path())?;
    init_schema(&conn)?;
    Ok(conn)
}

pub fn init_schema(conn: &Connection) -> SqlResult<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS media_items (
    uid TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    name TEXT NOT NULL,
    media_type TEXT NOT NULL,
    tmdb_id INTEGER,
    title TEXT,
    original_title TEXT,
    overview TEXT,
    poster_path TEXT,
    backdrop_path TEXT,
    rating REAL,
    runtime_minutes INTEGER,
    release_date TEXT,
    parsed_title TEXT,
    parsed_year INTEGER,
    season INTEGER,
    episode INTEGER,
    episode_name TEXT,
    episode_overview TEXT,
    episode_still_path TEXT,
    episode_runtime INTEGER,
    episode_meta_fetched INTEGER NOT NULL DEFAULT 0,
    trailer_key TEXT,
    trailer_fetched INTEGER NOT NULL DEFAULT 0,
    missing INTEGER NOT NULL DEFAULT 0,
    scanned_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    tmdb_attempted_at INTEGER
)",
        [],
    )?;

    ensure_media_item_columns(conn)?;

    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_tmdb ON media_items(tmdb_id)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_type ON media_items(media_type)",
        [],
    )?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS watch_status (
        file_path TEXT PRIMARY KEY,
        watched INTEGER NOT NULL DEFAULT 0,
        position REAL,
        duration REAL,
        updated_at INTEGER NOT NULL
    )",
        [],
    )?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS external_ratings (
        tmdb_id INTEGER NOT NULL,
        media_type TEXT NOT NULL,
        rating_kp REAL,
        rating_imdb REAL,
        series_length INTEGER,
        fetched_at INTEGER NOT NULL,
        found INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (tmdb_id, media_type)
    )",
        [],
    )?;

    Ok(())
}

fn ensure_media_item_columns(conn: &Connection) -> SqlResult<()> {
    let add_if_missing = |name: &str, sql: &str| -> SqlResult<()> {
        let has: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('media_items') WHERE name = ?1",
            rusqlite::params![name],
            |row| row.get(0),
        )?;
        if has == 0 {
            conn.execute(sql, [])?;
        }
        Ok(())
    };

    add_if_missing(
        "missing",
        "ALTER TABLE media_items ADD COLUMN missing INTEGER NOT NULL DEFAULT 0",
    )?;
    add_if_missing(
        "runtime_minutes",
        "ALTER TABLE media_items ADD COLUMN runtime_minutes INTEGER",
    )?;
    add_if_missing(
        "episode_runtime",
        "ALTER TABLE media_items ADD COLUMN episode_runtime INTEGER",
    )?;
    add_if_missing(
        "tmdb_attempted_at",
        "ALTER TABLE media_items ADD COLUMN tmdb_attempted_at INTEGER",
    )?;

    Ok(())
}

pub fn mark_watched(
    conn: &Connection,
    file_path: &str,
    position: f64,
    duration: f64,
) -> SqlResult<()> {
    let watched = if duration > 0.0 && position / duration >= 0.95 {
        1i64
    } else {
        0i64
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.execute(
        "INSERT OR REPLACE INTO watch_status
         (file_path, watched, position, duration, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![file_path, watched, position, duration, now],
    )?;

    Ok(())
}

pub fn get_in_progress(conn: &Connection) -> Vec<WatchStatus> {
    let mut stmt = match conn.prepare(
        "SELECT file_path, watched, position, duration, updated_at
         FROM watch_status
         WHERE watched = 0
           AND duration > 0
           AND position / duration >= 0.05
           AND position / duration <= 0.95
         ORDER BY updated_at DESC",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let rows = stmt.query_map([], |row| {
        Ok(WatchStatus {
            file_path: row.get(0)?,
            position: row.get(2)?,
            duration: row.get(3)?,
        })
    });

    match rows {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn get_watch_info(conn: &Connection, file_path: &str) -> WatchInfo {
    conn.query_row(
        "SELECT watched, position, duration
         FROM watch_status
         WHERE file_path = ?1",
        rusqlite::params![file_path],
        |row| {
            Ok(WatchInfo {
                watched: row.get::<_, i64>(0)? != 0,
                position: row.get(1)?,
                duration: row.get(2)?,
            })
        },
    )
    .optional()
    .unwrap_or(None)
    .unwrap_or_default()
}

pub fn set_watched_bulk(conn: &Connection, paths: &[String], watched: bool) -> SqlResult<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let tx = conn.unchecked_transaction()?;

    for path in paths {
        if watched {
            tx.execute(
                "INSERT INTO watch_status (file_path, watched, position, duration, updated_at)
                VALUES (?1, 1, 0, 0, ?2)
                ON CONFLICT(file_path) DO UPDATE SET watched = 1, position = 0, duration = 0",
                rusqlite::params![path, now],
            )?;
        } else {
            tx.execute(
                "INSERT INTO watch_status (file_path, watched, position, duration, updated_at)
                 VALUES (?1, 0, 0, 0, ?2)
                 ON CONFLICT(file_path) DO UPDATE SET watched = 0, position = 0",
                rusqlite::params![path, now],
            )?;
        }
    }

    tx.commit()?;
    Ok(())
}

pub fn find_by_uid(conn: &Connection, uid: &str) -> Option<MediaItem> {
    conn.query_row(
        "SELECT uid, path, name, media_type, tmdb_id, title, original_title, overview,
                poster_path, backdrop_path,
                rating, runtime_minutes, release_date, parsed_title, parsed_year, season, episode,
                episode_name, episode_overview, episode_still_path, episode_runtime,
                episode_meta_fetched,
                trailer_key, trailer_fetched, missing,
                scanned_at, updated_at, tmdb_attempted_at
         FROM media_items WHERE uid = ?1",
        rusqlite::params![uid],
        |row| {
            Ok(MediaItem {
                uid: row.get(0)?,
                path: row.get(1)?,
                name: row.get(2)?,
                media_type: row.get(3)?,
                tmdb_id: row.get(4)?,
                title: row.get(5)?,
                original_title: row.get(6)?,
                overview: row.get(7)?,
                poster_path: row.get(8)?,
                backdrop_path: row.get(9)?,
                rating: row.get(10)?,
                runtime_minutes: row.get(11)?,
                release_date: row.get(12)?,
                parsed_title: row.get(13)?,
                parsed_year: row.get(14)?,
                season: row.get(15)?,
                episode: row.get(16)?,
                episode_name: row.get(17)?,
                episode_overview: row.get(18)?,
                episode_still_path: row.get(19)?,
                episode_runtime: row.get(20)?,
                episode_meta_fetched: row.get::<_, i64>(21)? != 0,
                trailer_key: row.get(22)?,
                trailer_fetched: row.get::<_, i64>(23)? != 0,
                missing: row.get::<_, i64>(24)? != 0,
                scanned_at: row.get(25)?,
                updated_at: row.get(26)?,
                tmdb_attempted_at: row.get(27)?,
            })
        },
    )
    .optional()
    .unwrap_or(None)
}

pub fn insert_media_item(conn: &Connection, item: &MediaItem) -> SqlResult<()> {
    conn.execute(
        "INSERT OR REPLACE INTO media_items
         (uid, path, name, media_type, tmdb_id, title, original_title, overview,
          poster_path, backdrop_path, rating, runtime_minutes, release_date,
          parsed_title, parsed_year, season, episode,
          episode_name, episode_overview, episode_still_path, episode_runtime,
          episode_meta_fetched,
          trailer_key, trailer_fetched, missing,
          scanned_at, updated_at, tmdb_attempted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                 ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
        rusqlite::params![
            item.uid,
            item.path,
            item.name,
            item.media_type,
            item.tmdb_id,
            item.title,
            item.original_title,
            item.overview,
            item.poster_path,
            item.backdrop_path,
            item.rating,
            item.runtime_minutes,
            item.release_date,
            item.parsed_title,
            item.parsed_year,
            item.season,
            item.episode,
            item.episode_name,
            item.episode_overview,
            item.episode_still_path,
            item.episode_runtime,
            if item.episode_meta_fetched { 1i64 } else { 0i64 },
            item.trailer_key,
            if item.trailer_fetched { 1i64 } else { 0i64 },
            if item.missing { 1i64 } else { 0i64 },
            item.scanned_at,
            item.updated_at,
            item.tmdb_attempted_at,
        ],
    )?;
    Ok(())
}

pub fn update_path(conn: &Connection, uid: &str, new_path: &str) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items SET path = ?1, missing = 0, updated_at = ?2 WHERE uid = ?3",
        rusqlite::params![new_path, now, uid],
    )?;
    Ok(())
}

pub fn update_tmdb(
    conn: &Connection,
    uid: &str,
    tmdb_id: u32,
    title: &str,
    original_title: Option<&str>,
    overview: Option<&str>,
    poster_path: Option<&str>,
    backdrop_path: Option<&str>,
    rating: Option<f64>,
    runtime_minutes: Option<u32>,
    release_date: Option<&str>,
) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items
         SET tmdb_id = ?1, title = ?2, original_title = ?3, overview = ?4,
             poster_path = ?5, backdrop_path = ?6, rating = ?7,
             runtime_minutes = ?8, release_date = ?9,
             updated_at = ?10
         WHERE uid = ?11",
        rusqlite::params![
            tmdb_id,
            title,
            original_title,
            overview,
            poster_path,
            backdrop_path,
            rating,
            runtime_minutes,
            release_date,
            now,
            uid,
        ],
    )?;
    Ok(())
}

pub fn update_tmdb_for_uids(
    conn: &Connection,
    uids: &[String],
    tmdb_id: u32,
    title: &str,
    original_title: Option<&str>,
    overview: Option<&str>,
    poster_path: Option<&str>,
    backdrop_path: Option<&str>,
    rating: Option<f64>,
    runtime_minutes: Option<u32>,
    release_date: Option<&str>,
) -> SqlResult<usize> {
    let now = now_ts();
    let tx = conn.unchecked_transaction()?;

    let mut count = 0;
    for uid in uids {
        let affected = tx.execute(
            "UPDATE media_items
             SET tmdb_id = ?1, title = ?2, original_title = ?3, overview = ?4,
                 poster_path = ?5, backdrop_path = ?6, rating = ?7,
                 runtime_minutes = ?8, release_date = ?9,
                 updated_at = ?10
             WHERE uid = ?11",
            rusqlite::params![
                tmdb_id,
                title,
                original_title,
                overview,
                poster_path,
                backdrop_path,
                rating,
                runtime_minutes,
                release_date,
                now,
                uid,
            ],
        )?;
        count += affected;
    }

    tx.commit()?;
    Ok(count)
}

pub fn get_all_media_items(conn: &Connection) -> Vec<MediaItem> {
    let mut stmt = match conn.prepare(
        "SELECT uid, path, name, media_type, tmdb_id, title, original_title, overview, poster_path, backdrop_path,
                rating, runtime_minutes, release_date, parsed_title, parsed_year, season, episode,
                episode_name, episode_overview, episode_still_path, episode_runtime,
                episode_meta_fetched,
                trailer_key, trailer_fetched, missing,
                scanned_at, updated_at, tmdb_attempted_at
         FROM media_items
         WHERE missing = 0",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let rows = stmt.query_map([], |row| {
        Ok(MediaItem {
            uid: row.get(0)?,
            path: row.get(1)?,
            name: row.get(2)?,
            media_type: row.get(3)?,
            tmdb_id: row.get(4)?,
            title: row.get(5)?,
            original_title: row.get(6)?,
            overview: row.get(7)?,
            poster_path: row.get(8)?,
            backdrop_path: row.get(9)?,
            rating: row.get(10)?,
            runtime_minutes: row.get(11)?,
            release_date: row.get(12)?,
            parsed_title: row.get(13)?,
            parsed_year: row.get(14)?,
            season: row.get(15)?,
            episode: row.get(16)?,
            episode_name: row.get(17)?,
            episode_overview: row.get(18)?,
            episode_still_path: row.get(19)?,
            episode_runtime: row.get(20)?,
            episode_meta_fetched: row.get::<_, i64>(21)? != 0,
            trailer_key: row.get(22)?,
            trailer_fetched: row.get::<_, i64>(23)? != 0,
            missing: row.get::<_, i64>(24)? != 0,
            scanned_at: row.get(25)?,
            updated_at: row.get(26)?,
            tmdb_attempted_at: row.get(27)?,
        })
    });

    match rows {
        Ok(iter) => iter
            .filter_map(|r| match r {
                Ok(v) => Some(v),
                Err(e) => {
                    crate::log_info!("get_all_media_items row error: {}", e);
                    None
                }
            })
            .collect(),
        Err(e) => {
            crate::log_info!("get_all_media_items prepare error: {}", e);
            Vec::new()
        }
    }
}

pub fn get_undefined(conn: &Connection) -> Vec<MediaItem> {
    let mut stmt = match conn.prepare(
        "SELECT uid, path, name, media_type, tmdb_id, title, original_title, overview, poster_path, backdrop_path,
                rating, runtime_minutes, release_date, parsed_title, parsed_year, season, episode,
                episode_name, episode_overview, episode_still_path, episode_runtime,
                episode_meta_fetched, trailer_key, trailer_fetched, missing,
                scanned_at, updated_at, tmdb_attempted_at
         FROM media_items
         WHERE tmdb_id IS NULL AND missing = 0",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let rows = stmt.query_map([], |row| {
        Ok(MediaItem {
            uid: row.get(0)?,
            path: row.get(1)?,
            name: row.get(2)?,
            media_type: row.get(3)?,
            tmdb_id: row.get(4)?,
            title: row.get(5)?,
            original_title: row.get(6)?,
            overview: row.get(7)?,
            poster_path: row.get(8)?,
            backdrop_path: row.get(9)?,
            rating: row.get(10)?,
            runtime_minutes: row.get(11)?,
            release_date: row.get(12)?,
            parsed_title: row.get(13)?,
            parsed_year: row.get(14)?,
            season: row.get(15)?,
            episode: row.get(16)?,
            episode_name: row.get(17)?,
            episode_overview: row.get(18)?,
            episode_still_path: row.get(19)?,
            episode_runtime: row.get(20)?,
            episode_meta_fetched: row.get::<_, i64>(21)? != 0,
            trailer_key: row.get(22)?,
            trailer_fetched: row.get::<_, i64>(23)? != 0,
            missing: row.get::<_, i64>(24)? != 0,
            scanned_at: row.get(25)?,
            updated_at: row.get(26)?,
            tmdb_attempted_at: row.get(27)?,
        })
    });

    match rows {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn update_episode_meta(
    conn: &Connection,
    uid: &str,
    episode_name: Option<&str>,
    episode_overview: Option<&str>,
    episode_still_path: Option<&str>,
    episode_runtime: Option<u32>,
) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items
         SET episode_name = ?1, episode_overview = ?2, episode_still_path = ?3,
             episode_runtime = ?4,
             episode_meta_fetched = 1, updated_at = ?5
         WHERE uid = ?6",
        rusqlite::params![
            episode_name,
            episode_overview,
            episode_still_path,
            episode_runtime,
            now,
            uid,
        ],
    )?;
    Ok(())
}

pub fn get_trailer_state(conn: &Connection, uid: &str) -> Option<(Option<String>, bool)> {
    conn.query_row(
        "SELECT trailer_key, trailer_fetched FROM media_items WHERE uid = ?1",
        rusqlite::params![uid],
        |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)? != 0)),
    )
    .optional()
    .unwrap_or(None)
}

pub fn set_trailer(conn: &Connection, uid: &str, trailer_key: Option<&str>) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items
         SET trailer_key = ?1, trailer_fetched = 1, updated_at = ?2
         WHERE uid = ?3",
        rusqlite::params![trailer_key, now, uid],
    )?;
    Ok(())
}

pub fn mark_missing(conn: &Connection, uid: &str) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items SET missing = 1, updated_at = ?1 WHERE uid = ?2",
        rusqlite::params![now, uid],
    )?;
    Ok(())
}

pub fn clear_missing(conn: &Connection, uid: &str) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items SET missing = 0, updated_at = ?1 WHERE uid = ?2 AND missing = 1",
        rusqlite::params![now, uid],
    )?;
    Ok(())
}

pub fn mark_missing_not_in(
    conn: &Connection,
    found_uids: &HashSet<String>,
    valid_folders: &[String],
) -> SqlResult<usize> {
    if valid_folders.is_empty() {
        return Ok(0);
    }

    let mut stmt = conn.prepare("SELECT uid, path FROM media_items WHERE missing = 0")?;
    let candidates: Vec<String> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .filter_map(|r| r.ok())
        .filter(|(_, path)| valid_folders.iter().any(|f| path_under_folder(path, f)))
        .filter(|(uid, _)| !found_uids.contains(uid))
        .map(|(uid, _)| uid)
        .collect();

    if candidates.is_empty() {
        return Ok(0);
    }

    let tx = conn.unchecked_transaction()?;
    for uid in &candidates {
        mark_missing(&tx, uid)?;
    }
    tx.commit()?;
    Ok(candidates.len())
}

pub fn path_under_folder(path: &str, folder: &str) -> bool {
    if !path.starts_with(folder) {
        return false;
    }
    let rest = &path[folder.len()..];
    if rest.is_empty() {
        return true;
    }
    let first = rest.chars().next().unwrap();
    first == '\\' || first == '/'
}

// ---------------------------------------------------------------------------
// LUMI-29: retry TMDB lookup for unmatched items
// ---------------------------------------------------------------------------

/// Возвращает несопоставленные элементы, которые пора повторить:
/// `tmdb_id IS NULL`, `missing = 0`, и `tmdb_attempted_at` либо NULL
/// (ещё не пробовали), либо старше `backoff_secs`.
/// Сортировка — по `scanned_at` (сначала старые).
pub fn get_unmatched_for_retry(
    conn: &Connection,
    backoff_secs: i64,
    limit: usize,
) -> Vec<MediaItem> {
    let now = now_ts();
    let cutoff = now - backoff_secs;

    let mut stmt = match conn.prepare(
        "SELECT uid, path, name, media_type, tmdb_id, title, original_title, overview,
                poster_path, backdrop_path,
                rating, runtime_minutes, release_date, parsed_title, parsed_year, season, episode,
                episode_name, episode_overview, episode_still_path, episode_runtime,
                episode_meta_fetched,
                trailer_key, trailer_fetched, missing,
                scanned_at, updated_at, tmdb_attempted_at
         FROM media_items
         WHERE tmdb_id IS NULL
           AND missing = 0
           AND (tmdb_attempted_at IS NULL OR tmdb_attempted_at <= ?1)
         ORDER BY scanned_at ASC
         LIMIT ?2",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let rows = stmt.query_map(rusqlite::params![cutoff, limit as i64], |row| {
        Ok(MediaItem {
            uid: row.get(0)?,
            path: row.get(1)?,
            name: row.get(2)?,
            media_type: row.get(3)?,
            tmdb_id: row.get(4)?,
            title: row.get(5)?,
            original_title: row.get(6)?,
            overview: row.get(7)?,
            poster_path: row.get(8)?,
            backdrop_path: row.get(9)?,
            rating: row.get(10)?,
            runtime_minutes: row.get(11)?,
            release_date: row.get(12)?,
            parsed_title: row.get(13)?,
            parsed_year: row.get(14)?,
            season: row.get(15)?,
            episode: row.get(16)?,
            episode_name: row.get(17)?,
            episode_overview: row.get(18)?,
            episode_still_path: row.get(19)?,
            episode_runtime: row.get(20)?,
            episode_meta_fetched: row.get::<_, i64>(21)? != 0,
            trailer_key: row.get(22)?,
            trailer_fetched: row.get::<_, i64>(23)? != 0,
            missing: row.get::<_, i64>(24)? != 0,
            scanned_at: row.get(25)?,
            updated_at: row.get(26)?,
            tmdb_attempted_at: row.get(27)?,
        })
    });

    match rows {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Помечает запись как «попытка матча была» (сейчас). Используется при
/// неудачном матче в retry-секции, чтобы не долбить TMDB каждый скан.
pub fn mark_tmdb_attempted(conn: &Connection, uid: &str) -> SqlResult<()> {
    let now = now_ts();
    conn.execute(
        "UPDATE media_items SET tmdb_attempted_at = ?1, updated_at = ?2 WHERE uid = ?3",
        rusqlite::params![now, now, uid],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// LUMI-31: external ratings (poiskkino.dev)
// ---------------------------------------------------------------------------

pub fn get_external_ratings(
    conn: &Connection,
    tmdb_id: u32,
    media_type: &str,
) -> Option<ExternalRatings> {
    conn.query_row(
        "SELECT tmdb_id, media_type, rating_kp, rating_imdb, series_length, fetched_at, found
         FROM external_ratings
         WHERE tmdb_id = ?1 AND media_type = ?2",
        rusqlite::params![tmdb_id, media_type],
        |row| {
            Ok(ExternalRatings {
                tmdb_id: row.get(0)?,
                media_type: row.get(1)?,
                rating_kp: row.get(2)?,
                rating_imdb: row.get(3)?,
                series_length: row.get(4)?,
                fetched_at: row.get(5)?,
                found: row.get::<_, i64>(6)? != 0,
            })
        },
    )
    .optional()
    .unwrap_or(None)
}

pub fn upsert_external_ratings(conn: &Connection, r: &ExternalRatings) -> SqlResult<()> {
    conn.execute(
        "INSERT INTO external_ratings
         (tmdb_id, media_type, rating_kp, rating_imdb, series_length, fetched_at, found)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(tmdb_id, media_type) DO UPDATE SET
             rating_kp = excluded.rating_kp,
             rating_imdb = excluded.rating_imdb,
             series_length = excluded.series_length,
             fetched_at = excluded.fetched_at,
             found = excluded.found",
        rusqlite::params![
            r.tmdb_id,
            r.media_type,
            r.rating_kp,
            r.rating_imdb,
            r.series_length,
            r.fetched_at,
            if r.found { 1i64 } else { 0i64 },
        ],
    )?;
    Ok(())
}

pub fn avg_episode_runtime(conn: &Connection, tmdb_id: u32) -> Option<u32> {
    let avg: Option<f64> = conn
        .query_row(
            "SELECT AVG(episode_runtime) FROM media_items
             WHERE tmdb_id = ?1 AND media_type = 'tv_shows' AND episode_runtime IS NOT NULL",
            rusqlite::params![tmdb_id],
            |row| row.get(0),
        )
        .ok()
        .flatten();

    avg.map(|a| a.round() as u32)
}

// ---------------------------------------------------------------------------
// LUMI-32: previous episode paths
// ---------------------------------------------------------------------------

/// Возвращает `path`'ы эпизодов того же шоу (тот же `tmdb_id`), которые
/// идут строго раньше текущего `(season, episode)`.
pub fn previous_episode_paths(conn: &Connection, current_path: &str) -> Vec<String> {
    let current: Option<(Option<u32>, Option<u32>, Option<u32>, String)> = conn
        .query_row(
            "SELECT tmdb_id, season, episode, media_type FROM media_items WHERE path = ?1",
            rusqlite::params![current_path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .unwrap_or(None);

    let Some((Some(tmdb_id), Some(season), Some(episode), media_type)) = current else {
        return Vec::new();
    };

    if media_type != "tv_shows" {
        return Vec::new();
    }

    let mut stmt = match conn.prepare(
        "SELECT path FROM media_items
         WHERE media_type = 'tv_shows'
           AND tmdb_id = ?1
           AND missing = 0
           AND season IS NOT NULL
           AND episode IS NOT NULL
           AND (season < ?2 OR (season = ?2 AND episode < ?3))",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    // Явная локальная переменная: обходит lifetime-ошибку с temporary
    // в хвосте блока (MappedRows заимствует `stmt`).
    let result: Vec<String> = match stmt.query_map(
        rusqlite::params![tmdb_id, season, episode],
        |row| row.get(0),
    ) {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::collections::HashSet;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn
    }

    fn sample_item(uid: &str, path: &str) -> MediaItem {
        MediaItem {
            uid: uid.to_string(),
            path: path.to_string(),
            name: path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("f.mkv")
                .to_string(),
            media_type: "movie".to_string(),
            tmdb_id: Some(1),
            title: Some("T".to_string()),
            original_title: None,
            overview: None,
            poster_path: None,
            backdrop_path: None,
            rating: None,
            runtime_minutes: None,
            release_date: None,
            parsed_title: "T".to_string(),
            parsed_year: None,
            season: None,
            episode: None,
            episode_name: None,
            episode_overview: None,
            episode_still_path: None,
            episode_runtime: None,
            episode_meta_fetched: false,
            trailer_key: None,
            trailer_fetched: false,
            missing: false,
            scanned_at: 0,
            updated_at: 0,
            tmdb_attempted_at: None,
        }
    }

    #[test]
    fn schema_has_missing_column_default_false() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "/f/a.mkv")).unwrap();
        assert!(!find_by_uid(&conn, "u1").unwrap().missing);
    }

    #[test]
    fn schema_has_runtime_columns() {
        let conn = test_conn();
        let mut item = sample_item("u1", "/f/a.mkv");
        item.runtime_minutes = Some(120);
        item.episode_runtime = Some(45);
        insert_media_item(&conn, &item).unwrap();
        let read = find_by_uid(&conn, "u1").unwrap();
        assert_eq!(read.runtime_minutes, Some(120));
        assert_eq!(read.episode_runtime, Some(45));
    }

    #[test]
    fn ensure_media_item_columns_is_idempotent() {
        let conn = test_conn();
        ensure_media_item_columns(&conn).unwrap();
        ensure_media_item_columns(&conn).unwrap();
        insert_media_item(&conn, &sample_item("u1", "/f/a.mkv")).unwrap();
    }

    #[test]
    fn mark_missing_sets_flag() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "/f/a.mkv")).unwrap();
        mark_missing(&conn, "u1").unwrap();
        assert!(find_by_uid(&conn, "u1").unwrap().missing);
    }

    #[test]
    fn clear_missing_resets_flag() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "/f/a.mkv")).unwrap();
        mark_missing(&conn, "u1").unwrap();
        clear_missing(&conn, "u1").unwrap();
        assert!(!find_by_uid(&conn, "u1").unwrap().missing);
    }

    #[test]
    fn get_all_media_items_excludes_missing() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "/f/a.mkv")).unwrap();
        insert_media_item(&conn, &sample_item("u2", "/f/b.mkv")).unwrap();
        mark_missing(&conn, "u2").unwrap();
        let all = get_all_media_items(&conn);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].uid, "u1");
    }

    #[test]
    fn get_undefined_excludes_missing() {
        let conn = test_conn();
        let mut a = sample_item("u1", "/f/a.mkv");
        a.tmdb_id = None;
        let mut b = sample_item("u2", "/f/b.mkv");
        b.tmdb_id = None;
        insert_media_item(&conn, &a).unwrap();
        insert_media_item(&conn, &b).unwrap();
        mark_missing(&conn, "u2").unwrap();
        let undef = get_undefined(&conn);
        assert_eq!(undef.len(), 1);
        assert_eq!(undef[0].uid, "u1");
    }

    #[test]
    fn mark_missing_not_in_marks_only_absent_items_in_valid_folders() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "Z:\\movies\\a.mkv")).unwrap();
        insert_media_item(&conn, &sample_item("u2", "Z:\\movies\\b.mkv")).unwrap();
        insert_media_item(&conn, &sample_item("u3", "Y:\\other\\c.mkv")).unwrap();

        let mut found = HashSet::new();
        found.insert("u1".to_string());

        let folders = vec!["Z:\\movies".to_string()];
        assert_eq!(mark_missing_not_in(&conn, &found, &folders).unwrap(), 1);

        assert!(!find_by_uid(&conn, "u1").unwrap().missing);
        assert!(find_by_uid(&conn, "u2").unwrap().missing);
        assert!(!find_by_uid(&conn, "u3").unwrap().missing);
    }

    #[test]
    fn mark_missing_not_in_skips_when_no_valid_folders() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "Z:\\movies\\a.mkv")).unwrap();
        let found: HashSet<String> = HashSet::new();
        let folders: Vec<String> = Vec::new();
        assert_eq!(mark_missing_not_in(&conn, &found, &folders).unwrap(), 0);
        assert!(!find_by_uid(&conn, "u1").unwrap().missing);
    }

    #[test]
    fn mark_missing_not_in_is_idempotent() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "Z:\\movies\\a.mkv")).unwrap();
        let folders = vec!["Z:\\movies".to_string()];
        let empty = HashSet::new();
        assert_eq!(mark_missing_not_in(&conn, &empty, &folders).unwrap(), 1);
        assert_eq!(mark_missing_not_in(&conn, &empty, &folders).unwrap(), 0);
    }

    #[test]
    fn update_path_clears_missing() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("u1", "/old/a.mkv")).unwrap();
        mark_missing(&conn, "u1").unwrap();
        update_path(&conn, "u1", "/new/a.mkv").unwrap();
        let item = find_by_uid(&conn, "u1").unwrap();
        assert!(!item.missing);
        assert_eq!(item.path, "/new/a.mkv");
    }

    #[test]
    fn path_under_folder_handles_separators_and_prefix_traps() {
        assert!(path_under_folder("Z:\\movies\\a.mkv", "Z:\\movies"));
        assert!(path_under_folder("Z:\\movies/sub/a.mkv", "Z:\\movies"));
        assert!(path_under_folder("Z:\\movies", "Z:\\movies"));
        assert!(!path_under_folder("Z:\\movies2\\a.mkv", "Z:\\movies"));
        assert!(!path_under_folder("Y:\\other\\a.mkv", "Z:\\movies"));
        assert!(!path_under_folder("Z:\\MOVIES\\a.mkv", "Z:\\movies"));
    }

    // --- LUMI-31: external_ratings ---

    #[test]
    fn external_ratings_roundtrip() {
        let conn = test_conn();
        let r = ExternalRatings {
            tmdb_id: 550,
            media_type: "movie".to_string(),
            rating_kp: Some(8.5),
            rating_imdb: Some(8.8),
            series_length: None,
            fetched_at: 1_700_000_000,
            found: true,
        };
        upsert_external_ratings(&conn, &r).unwrap();
        let got = get_external_ratings(&conn, 550, "movie").unwrap();
        assert_eq!(got.rating_kp, Some(8.5));
        assert_eq!(got.rating_imdb, Some(8.8));
        assert!(got.found);
    }

    #[test]
    fn external_ratings_upsert_updates_existing() {
        let conn = test_conn();
        let mut r = ExternalRatings {
            tmdb_id: 550,
            media_type: "movie".to_string(),
            rating_kp: Some(8.5),
            rating_imdb: None,
            series_length: None,
            fetched_at: 100,
            found: true,
        };
        upsert_external_ratings(&conn, &r).unwrap();
        r.rating_imdb = Some(8.8);
        r.fetched_at = 200;
        upsert_external_ratings(&conn, &r).unwrap();
        let got = get_external_ratings(&conn, 550, "movie").unwrap();
        assert_eq!(got.rating_imdb, Some(8.8));
        assert_eq!(got.fetched_at, 200);
    }

    #[test]
    fn external_ratings_returns_none_for_missing_row() {
        let conn = test_conn();
        assert!(get_external_ratings(&conn, 999, "movie").is_none());
    }

    // --- LUMI-31: avg_episode_runtime ---

    fn sample_episode(uid: &str, tmdb_id: u32, runtime: Option<u32>) -> MediaItem {
        let mut item = sample_item(uid, &format!("/tv/{}.mkv", uid));
        item.media_type = "tv_shows".to_string();
        item.tmdb_id = Some(tmdb_id);
        item.season = Some(1);
        item.episode = Some(1);
        item.episode_runtime = runtime;
        item
    }

    #[test]
    fn avg_episode_runtime_none_when_no_data() {
        let conn = test_conn();
        assert_eq!(avg_episode_runtime(&conn, 42), None);
    }

    #[test]
    fn avg_episode_runtime_averages_non_null() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_episode("e1", 42, Some(40))).unwrap();
        insert_media_item(&conn, &sample_episode("e2", 42, Some(50))).unwrap();
        insert_media_item(&conn, &sample_episode("e3", 42, None)).unwrap();
        assert_eq!(avg_episode_runtime(&conn, 42), Some(45));
    }

    #[test]
    fn avg_episode_runtime_ignores_other_shows() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_episode("e1", 42, Some(40))).unwrap();
        insert_media_item(&conn, &sample_episode("e2", 99, Some(120))).unwrap();
        assert_eq!(avg_episode_runtime(&conn, 42), Some(40));
    }

    #[test]
    fn avg_episode_runtime_ignores_movies() {
        let conn = test_conn();
        let mut movie = sample_item("m1", "/m/a.mkv");
        movie.tmdb_id = Some(42);
        movie.runtime_minutes = Some(120);
        insert_media_item(&conn, &movie).unwrap();
        assert_eq!(avg_episode_runtime(&conn, 42), None);
    }

    // --- LUMI-32: previous_episode_paths ---

    fn sample_tv(uid: &str, tmdb_id: u32, season: u32, episode: u32) -> MediaItem {
        let mut item = sample_item(uid, &format!("/tv/{}.mkv", uid));
        item.media_type = "tv_shows".to_string();
        item.tmdb_id = Some(tmdb_id);
        item.season = Some(season);
        item.episode = Some(episode);
        item
    }

    #[test]
    fn previous_episode_paths_returns_earlier_episodes_only() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_tv("e1", 42, 1, 1)).unwrap();
        insert_media_item(&conn, &sample_tv("e2", 42, 1, 2)).unwrap();
        insert_media_item(&conn, &sample_tv("e3", 42, 2, 1)).unwrap();
        insert_media_item(&conn, &sample_tv("e4", 42, 2, 2)).unwrap();

        let prev = previous_episode_paths(&conn, "/tv/e3.mkv");
        assert_eq!(prev.len(), 2);
        assert!(prev.contains(&"/tv/e1.mkv".to_string()));
        assert!(prev.contains(&"/tv/e2.mkv".to_string()));
    }

    #[test]
    fn previous_episode_paths_empty_for_first_episode() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_tv("e1", 42, 1, 1)).unwrap();
        assert!(previous_episode_paths(&conn, "/tv/e1.mkv").is_empty());
    }

    #[test]
    fn previous_episode_paths_ignores_other_shows() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_tv("e1", 42, 1, 1)).unwrap();
        insert_media_item(&conn, &sample_tv("e2", 99, 1, 1)).unwrap();
        insert_media_item(&conn, &sample_tv("e3", 42, 1, 2)).unwrap();

        let prev = previous_episode_paths(&conn, "/tv/e3.mkv");
        assert_eq!(prev, vec!["/tv/e1.mkv".to_string()]);
    }

    #[test]
    fn previous_episode_paths_empty_for_movie() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("m1", "/m/a.mkv")).unwrap();
        assert!(previous_episode_paths(&conn, "/m/a.mkv").is_empty());
    }

    #[test]
    fn previous_episode_paths_empty_when_unknown_path() {
        let conn = test_conn();
        assert!(previous_episode_paths(&conn, "/nope.mkv").is_empty());
    }

    #[test]
    fn previous_episode_paths_skips_missing() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_tv("e1", 42, 1, 1)).unwrap();
        insert_media_item(&conn, &sample_tv("e2", 42, 1, 2)).unwrap();
        mark_missing(&conn, "e1").unwrap();
        let prev = previous_episode_paths(&conn, "/tv/e2.mkv");
        assert!(prev.is_empty());
    }

    // --- LUMI-29: get_unmatched_for_retry / mark_tmdb_attempted ---

    fn sample_unmatched(uid: &str) -> MediaItem {
        let mut item = sample_item(uid, &format!("/u/{}.mkv", uid));
        item.tmdb_id = None;
        item
    }

    #[test]
    fn get_unmatched_for_retry_returns_never_attempted() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_unmatched("u1")).unwrap();
        let items = get_unmatched_for_retry(&conn, 3600, 50);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].uid, "u1");
    }

    #[test]
    fn get_unmatched_for_retry_skips_recent_attempts() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_unmatched("u1")).unwrap();
        mark_tmdb_attempted(&conn, "u1").unwrap();
        // Backoff 1 час, попытка только что — пропускаем.
        let items = get_unmatched_for_retry(&conn, 3600, 50);
        assert!(items.is_empty());
    }

    #[test]
    fn get_unmatched_for_retry_returns_old_attempts() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_unmatched("u1")).unwrap();
        // Искусственно ставим attempted_at в прошлое.
        conn.execute(
            "UPDATE media_items SET tmdb_attempted_at = 100 WHERE uid = 'u1'",
            [],
        )
        .unwrap();
        // Backoff 1 час; 100 — сильно раньше now.
        let items = get_unmatched_for_retry(&conn, 3600, 50);
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn get_unmatched_for_retry_skips_matched() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_item("m1", "/m/a.mkv")).unwrap(); // tmdb_id = Some(1)
        let items = get_unmatched_for_retry(&conn, 3600, 50);
        assert!(items.is_empty());
    }

    #[test]
    fn mark_tmdb_attempted_updates_timestamp() {
        let conn = test_conn();
        insert_media_item(&conn, &sample_unmatched("u1")).unwrap();
        assert!(find_by_uid(&conn, "u1").unwrap().tmdb_attempted_at.is_none());
        mark_tmdb_attempted(&conn, "u1").unwrap();
        assert!(find_by_uid(&conn, "u1").unwrap().tmdb_attempted_at.is_some());
    }
}