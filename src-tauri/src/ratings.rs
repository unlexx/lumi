use crate::cache::{self, ExternalRatings};
use serde::Serialize;
use tauri::Emitter;

/// Через сколько секунд повторно ходить в poiskkino.dev.
/// 30 дней = 30 * 86400 = 2 592 000.
const REFRESH_AFTER_SECS: i64 = 30 * 86_400;

/// DTO для фронта. `ExternalRatings` в `cache.rs` — внутренняя структура БД.
#[derive(Serialize, Debug, Clone)]
pub struct ExternalRatingsDto {
    pub rating_kp: Option<f64>,
    pub rating_imdb: Option<f64>,
    pub series_length: Option<u32>,
    pub fetched_at: i64,
    pub found: bool,
}

impl From<ExternalRatings> for ExternalRatingsDto {
    fn from(r: ExternalRatings) -> Self {
        Self {
            rating_kp: r.rating_kp,
            rating_imdb: r.rating_imdb,
            series_length: r.series_length,
            fetched_at: r.fetched_at,
            found: r.found,
        }
    }
}

/// LUMI-31: гарантирует наличие внешних рейтингов для (tmdb_id, media_type).
///
/// - Если в `external_ratings` есть свежая запись (< 30 дней) — возвращает её,
///   не ходит в сеть.
/// - Иначе делает `GET /v1.4/movie?externalId.tmdb={tmdb_id}` через прокси,
///   сохраняет `rating.kp`, `rating.imdb`, `seriesLength`.
/// - Если `found = 0` — рейтинги NULL, повторно не раньше 30 дней.
/// - Ошибка сети/прокси/лимита poiskkino.dev не ломает DetailView:
///   возвращаем то, что есть в кэше (или NULL), `fetched_at` не обновляем,
///   чтобы попробовать на следующем открытии.
#[tauri::command]
pub async fn ensure_external_ratings(
    app: tauri::AppHandle,
    tmdb_id: u32,
    media_type: String,
    state: tauri::State<'_, cache::AppState>,
) -> Result<ExternalRatingsDto, String> {
    let now = now_ts();

    // 1. Проверяем кэш
    {
        let conn = state.conn();
        if let Some(existing) = cache::get_external_ratings(&conn, tmdb_id, &media_type) {
            let age = now - existing.fetched_at;
            if age < REFRESH_AFTER_SECS {
                crate::log_info!(
                    "[ratings] cache HIT: {}={} (age {}s, found={})",
                    tmdb_id,
                    media_type,
                    age,
                    existing.found
                );
                return Ok(existing.into());
            }
        }
    }

    // 2. Ключ и клиент
    let api_key = std::env::var("POISKKINO_API_KEY")
        .map_err(|_| "POISKKINO_API_KEY not set in .env".to_string())?;
    let client = crate::tmdb::build_client(None)?;

    let url = format!(
        "https://api.poiskkino.dev/v1.4/movie?externalId.tmdb={}",
        tmdb_id
    );

    crate::log_info!(
        "[ratings] fetch: tmdb_id={} type={}",
        tmdb_id,
        media_type
    );

    // 3. Запрос
    let response = match client
        .get(&url)
        .header("X-API-KEY", &api_key)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            // Сетевая ошибка — не кэшируем, попробуем на следующем открытии.
            crate::log_info!("[ratings] network error for tmdb_id={}: {}", tmdb_id, e);
            return fallback_from_cache_or_empty(&state, tmdb_id, &media_type);
        }
    };

    if !response.status().is_success() {
        crate::log_info!(
            "[ratings] poiskkino.dev status {} for tmdb_id={} (not cached, will retry)",
            response.status(),
            tmdb_id
        );
        return fallback_from_cache_or_empty(&state, tmdb_id, &media_type);
    }

    let raw: serde_json::Value = match response.json().await {
        Ok(v) => v,
        Err(e) => {
            crate::log_info!("[ratings] parse error for tmdb_id={}: {}", tmdb_id, e);
            return fallback_from_cache_or_empty(&state, tmdb_id, &media_type);
        }
    };

    // 4. Разбор ответа. Формат poiskkino.dev: { docs: [...], total, limit, page, pages }.
    //    `externalId.tmdb` — фильтр поиска, поэтому формат списка, не одиночный объект.
    let doc = raw["docs"].as_array().and_then(|arr| arr.first());

    let (found, rating_kp, rating_imdb, series_length) = match doc {
        Some(d) => {
            let kp = d["rating"]["kp"].as_f64();
            let imdb = d["rating"]["imdb"].as_f64();
            let sl = d["seriesLength"].as_u64().map(|v| v as u32);
            (true, kp, imdb, sl)
        }
        None => (false, None, None, None),
    };

    let ratings = ExternalRatings {
        tmdb_id,
        media_type: media_type.clone(),
        rating_kp,
        rating_imdb,
        series_length,
        fetched_at: now,
        found,
    };

    // 5. Сохраняем
    {
        let conn = state.conn();
        if let Err(e) = cache::upsert_external_ratings(&conn, &ratings) {
            crate::log_info!("[ratings] upsert failed for tmdb_id={}: {}", tmdb_id, e);
        }
    }

    // 6. Эмитим событие — DetailView / LibraryView обновят UI
    app.emit(
        "external_ratings_updated",
        serde_json::json!({
            "tmdb_id": tmdb_id,
            "media_type": media_type,
            "rating_kp": ratings.rating_kp,
            "rating_imdb": ratings.rating_imdb,
            "series_length": ratings.series_length,
            "found": ratings.found,
        }),
    )
    .ok();

    crate::log_info!(
        "[ratings] fetched: tmdb_id={} found={} kp={:?} imdb={:?} series_length={:?}",
        tmdb_id,
        found,
        rating_kp,
        rating_imdb,
        series_length
    );

    Ok(ratings.into())
}

/// Возвращает то, что уже есть в кэше, либо пустой DTO.
/// Используется при ошибках сети — не кэшируем пустой результат,
/// чтобы попробовать ещё раз на следующем открытии.
fn fallback_from_cache_or_empty(
    state: &tauri::State<'_, cache::AppState>,
    tmdb_id: u32,
    media_type: &str,
) -> Result<ExternalRatingsDto, String> {
    let conn = state.conn();
    if let Some(existing) = cache::get_external_ratings(&conn, tmdb_id, media_type) {
        return Ok(existing.into());
    }
    Ok(ExternalRatingsDto {
        rating_kp: None,
        rating_imdb: None,
        series_length: None,
        fetched_at: 0,
        found: false,
    })
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}