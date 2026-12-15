<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { invoke, convertFileSrc } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { openUrl } from '@tauri-apps/plugin-opener'
import { onKeyStroke } from '@vueuse/core'
import type { VideoFile, TvShow, Episode, ExternalRatings } from '@/types'
import { usePlayer } from '@/composables/usePlayer'

const { play } = usePlayer()
const props = defineProps<{
    item: VideoFile | TvShow
}>()

const emit = defineEmits<{
    (e: 'close'): void
}>()

onKeyStroke('Escape', (e) => {
    e.preventDefault()
    emit('close')
})

function isShow(x: VideoFile | TvShow): x is TvShow {
    return 'seasons' in x
}

const isMovie = computed(() => !isShow(props.item))
const movie = computed<VideoFile | null>(() => (isMovie.value ? (props.item as VideoFile) : null))
const show = computed<TvShow | null>(() => (isShow(props.item) ? props.item : null))

const title = computed(() => {
    if (movie.value) return movie.value.tmdb?.title || movie.value.parsed.title
    return show.value?.title ?? ''
})

const year = computed(() => {
    if (movie.value) return movie.value.parsed.year
    return show.value?.year ?? null
})

const posterUrl = computed(() => {
    if (movie.value) return movie.value.tmdb?.poster_local || null
    return show.value?.tmdb?.poster_local || null
})

const backdropLocal = ref<string | null>(null)

const backdropPath = computed<string | null>(() => {
    if (movie.value) return movie.value.tmdb?.backdrop_path ?? null
    return show.value?.tmdb?.backdrop_path ?? null
})

const tmdbIdForBackdrop = computed<number | null>(() => {
    if (movie.value) return movie.value.tmdb?.id ?? null
    return show.value?.tmdb?.id ?? null
})

const backdropUrl = computed<string | null>(() => {
    if (backdropLocal.value) return convertFileSrc(backdropLocal.value)
    return posterUrl.value
})

const rating = computed(() => {
    if (movie.value) return movie.value.tmdb?.rating ?? null
    return show.value?.tmdb?.rating ?? null
})

const overview = computed(() => {
    if (movie.value) return movie.value.tmdb?.overview ?? null
    return show.value?.tmdb?.overview ?? null
})

// === LUMI-31: длительность и внешние рейтинги ===

const externalRatings = ref<ExternalRatings | null>(null)
const ratingsLoading = ref(false)

const mediaTypeForTmdb = computed(() => (movie.value ? 'movie' : 'tv_shows'))
const mediaTypeForRatings = computed(() => (movie.value ? 'movie' : 'tv'))

const tmdbIdForRatings = computed<number | null>(() => {
    if (movie.value) return movie.value.tmdb?.id ?? null
    return show.value?.tmdb?.id ?? null
})

/**
 * LUMI-31: длительность для hero.
 * Приоритет: TMDB `runtime_minutes` → poiskkino.dev `series_length` (только tv).
 */
const runtimeMinutes = computed<number | null>(() => {
    if (movie.value) return movie.value.tmdb?.runtime_minutes ?? null
    if (show.value?.tmdb?.runtime_minutes != null) return show.value.tmdb.runtime_minutes
    return externalRatings.value?.series_length ?? null
})

/** Рейтинг Кинопоиска / IMDb — только из внешних рейтингов. */
const ratingKp = computed<number | null>(() => externalRatings.value?.rating_kp ?? null)
const ratingImdb = computed<number | null>(() => externalRatings.value?.rating_imdb ?? null)

const hasAnyExternalRating = computed(
    () => ratingKp.value != null || ratingImdb.value != null
)

function formatRuntime(minutes: number | null | undefined): string {
    if (!minutes || minutes <= 0) return ''
    const h = Math.floor(minutes / 60)
    const m = minutes % 60
    if (h > 0 && m > 0) return `${h} ч ${m} мин`
    if (h > 0) return `${h} ч`
    return `${m} мин`
}

async function loadExternalRatings() {
    const id = tmdbIdForRatings.value
    if (!id) return
    ratingsLoading.value = true
    try {
        const r = await invoke<ExternalRatings>('ensure_external_ratings', {
            tmdbId: id,
            mediaType: mediaTypeForRatings.value,
        })
        externalRatings.value = r
    } catch (e) {
        console.warn('[DetailView] ensure_external_ratings failed:', e)
        externalRatings.value = null
    } finally {
        ratingsLoading.value = false
    }
}

const resumeMoviePosition = computed(() => {
    if (!movie.value) return null
    const m = movie.value
    if (m.watched) return null
    if (!m.position || m.position <= 0) return null
    if (m.duration && m.position / m.duration >= 0.95) return null
    return m.position
})

// === LUMI-24: trailer ===

type TrailerState = 'loading' | 'available' | 'hidden'

const trailerState = ref<TrailerState>('loading')
const trailerKey = ref<string | null>(null)
const trailerThumb = ref<string | null>(null)

const tmdbIdForTrailer = computed<number | null>(() => {
    if (movie.value) return movie.value.tmdb?.id ?? null
    return show.value?.tmdb?.id ?? null
})

const uidForTrailer = computed<string | null>(() => {
    if (movie.value) return movie.value.uid
    const first = show.value?.seasons[0]?.episodes[0]
    return first?.uid ?? null
})

async function openTrailer() {
    if (!trailerKey.value) return
    try {
        await openUrl(`https://youtu.be/${trailerKey.value}`)
    } catch (e) {
        console.error('[DetailView] openUrl failed:', e)
    }
}

async function openYoutubeSearch() {
    const uid = uidForTrailer.value
    if (!uid) return
    try {
        const url = await invoke<string>('get_youtube_search_url', { uid })
        await openUrl(url)
    } catch (e) {
        console.error('[DetailView] youtube search failed:', e)
    }
}

async function loadTrailer() {
    const tmdbId = tmdbIdForTrailer.value
    const uid = uidForTrailer.value
    if (!tmdbId || !uid) {
        trailerState.value = 'hidden'
        return
    }

    trailerState.value = 'loading'
    try {
        const key = await invoke<string | null>('fetch_trailer', {
            tmdbId,
            mediaType: mediaTypeForTmdb.value,
            uid
        })

        if (!key) {
            trailerState.value = 'hidden'
            return
        }

        trailerKey.value = key
        trailerState.value = 'available'

        try {
            const path = await invoke<string>('get_trailer_thumbnail', {
                tmdbId,
                mediaType: mediaTypeForTmdb.value,
                uid
            })
            trailerThumb.value = convertFileSrc(path)
        } catch (e) {
            console.warn('[DetailView] trailer thumbnail failed:', e)
        }
    } catch (e) {
        console.error('[DetailView] fetch_trailer failed:', e)
        trailerState.value = 'hidden'
    }
}

async function loadBackdrop() {
    const id = tmdbIdForBackdrop.value
    const path = backdropPath.value
    if (!id || !path) return
    try {
        const local = await invoke<string>('get_backdrop', {
            tmdbId: id,
            backdropPath: path
        })
        backdropLocal.value = local
    } catch (e) {
        console.warn('[DetailView] get_backdrop failed:', e)
    }
}

function episodesWatched(show: TvShow): number {
    return show.seasons.flatMap((s) => s.episodes).filter((e) => e.watched).length
}

function episodesTotal(show: TvShow): number {
    return show.seasons.flatMap((s) => s.episodes).length
}

const firstUnwatchedEpisode = computed<Episode | null>(() => {
    if (!show.value) return null
    for (const season of show.value.seasons) {
        for (const ep of season.episodes) {
            if (!ep.watched) return ep
        }
    }
    return null
})

function episodeLabel(ep: Episode): string {
    if (!show.value) return ''
    const season = show.value.seasons.find((s) => s.episodes.includes(ep))
    if (!season) return ''
    return `S${String(season.number).padStart(2, '0')}E${String(ep.number).padStart(2, '0')}`
}

function playMovie() {
    if (!movie.value) return
    play(movie.value.path, null)
}

function resumeMovie() {
    if (!movie.value || resumeMoviePosition.value === null) return
    play(movie.value.path, resumeMoviePosition.value)
}

function playEpisode(ep: Episode) {
    const start = ep.position && ep.position > 0 ? ep.position : null
    play(ep.path, start)
}

// === LUMI-18b: episode stills ===

const stills = ref<Record<string, string>>({})

function stillUrl(ep: Episode): string | null {
    if (stills.value[ep.uid]) return stills.value[ep.uid]
    if (ep.episode_still_local) return convertFileSrc(ep.episode_still_local)
    return null
}

async function mapLimit<T, R>(
    items: T[],
    limit: number,
    fn: (item: T) => Promise<R>
): Promise<R[]> {
    const results: R[] = new Array(items.length)
    let idx = 0
    const workers = Array.from(
        { length: Math.min(limit, items.length) },
        async () => {
            while (idx < items.length) {
                const i = idx++
                results[i] = await fn(items[i])
            }
        }
    )
    await Promise.all(workers)
    return results
}

// === LUMI-31: слушатель события обновления внешних рейтингов ===

let unlistenRatings: UnlistenFn | null = null

onMounted(async () => {
    // Слушаем обновления рейтингов для нашего тайтла.
    // (Событие приходит и от нашего собственного запроса — обновление идемпотентно.)
    unlistenRatings = await listen<{
        tmdb_id: number
        media_type: string
        rating_kp: number | null
        rating_imdb: number | null
        series_length: number | null
        found: boolean
    }>('external_ratings_updated', (event) => {
        const p = event.payload
        if (p.tmdb_id !== tmdbIdForRatings.value) return
        if (p.media_type !== mediaTypeForRatings.value) return
        externalRatings.value = {
            rating_kp: p.rating_kp,
            rating_imdb: p.rating_imdb,
            series_length: p.series_length,
            fetched_at: Math.floor(Date.now() / 1000),
            found: p.found,
        }
    })

    await Promise.all([
        loadTrailer(),
        loadBackdrop(),
        loadExternalRatings(),
    ])

    if (!show.value || !show.value.tmdb) return

    const tmdbId = show.value.tmdb.id
    const all: { ep: Episode; season: number }[] = []
    for (const s of show.value.seasons) {
        for (const ep of s.episodes) {
            all.push({ ep, season: s.number })
        }
    }

    // Этап 1: fetch meta (+ runtime эпизода из LUMI-31)
    const needMeta = all.filter((x) => !x.ep.episode_meta_fetched)
    if (needMeta.length) {
        console.log(`[DetailView] fetching meta for ${needMeta.length} episodes`)
        await mapLimit(needMeta, 4, async (x) => {
            try {
                const meta = await invoke<{
                    name: string | null
                    overview: string | null
                    still_url: string | null
                    still_path: string | null
                    runtime: number | null
                }>('fetch_episode_meta', {
                    tmdbId,
                    season: x.season,
                    episode: x.ep.number,
                    uid: x.ep.uid
                })
                x.ep.episode_name = meta.name
                x.ep.episode_overview = meta.overview
                x.ep.episode_still_path = meta.still_path
                x.ep.episode_runtime = meta.runtime
                x.ep.episode_meta_fetched = true
            } catch (e) {
                console.error(`[DetailView] fetch_episode_meta failed for ${x.ep.uid}:`, e)
            }
        })
    }

    // Этап 2: fetch stills
    const needStill = all.filter(
        (x) => x.ep.episode_still_path && !x.ep.episode_still_local
    )
    if (needStill.length) {
        console.log(`[DetailView] fetching stills for ${needStill.length} episodes`)
        await mapLimit(needStill, 4, async (x) => {
            try {
                const path = await invoke<string>('get_episode_still', {
                    tmdbId,
                    season: x.season,
                    episode: x.ep.number,
                    stillPath: x.ep.episode_still_path!
                })
                x.ep.episode_still_local = path
                stills.value[x.ep.uid] = convertFileSrc(path)
            } catch (e) {
                console.error(`[DetailView] get_episode_still failed for ${x.ep.uid}:`, e)
            }
        })
    }
})

onUnmounted(() => {
    if (unlistenRatings) {
        unlistenRatings()
        unlistenRatings = null
    }
})
</script>

<template>
    <div class="detail">
        <div class="detail-hero">
            <div class="hero-backdrop">
                <img v-if="backdropUrl" :src="backdropUrl" :alt="title" class="hero-image" />
            </div>

            <div class="hero-content">
                <div class="hero-poster">
                    <img v-if="posterUrl" :src="posterUrl" :alt="title" />
                    <div v-else class="poster-placeholder">—</div>
                </div>

                <div class="hero-info">
                    <h1>
                        {{ title }}
                        <span v-if="year" class="hero-year">({{ year }})</span>
                    </h1>

                    <!-- LUMI-31: рейтинги. TMDB — как референс, внешние — из poiskkino.dev. -->
                    <div class="hero-ratings">
                        <span v-if="rating" class="rating-item rating-tmdb" title="TMDB">
                            TMDB ★ {{ rating.toFixed(1) }}
                        </span>
                        <span v-if="ratingKp != null" class="rating-item rating-kp" title="Кинопоиск">
                            КП ★ {{ ratingKp.toFixed(1) }}
                        </span>
                        <span v-if="ratingImdb != null" class="rating-item rating-imdb" title="IMDb">
                            IMDb ★ {{ ratingImdb.toFixed(1) }}
                        </span>
                        <span v-if="ratingsLoading" class="rating-item rating-loading">…</span>
                    </div>

                    <!-- LUMI-31: длительность. Приоритет — TMDB, fallback — poiskkino.dev для сериала. -->
                    <div v-if="runtimeMinutes" class="hero-runtime">
                        {{ isMovie ? '' : 'Серия: ' }}{{ formatRuntime(runtimeMinutes) }}
                    </div>

                    <div v-if="show" class="hero-progress">
                        <template v-if="episodesWatched(show) === episodesTotal(show)">
                            ✓ Все просмотрено
                        </template>
                        <template v-else-if="episodesWatched(show) > 0">
                            Осталось {{ episodesTotal(show) - episodesWatched(show) }} из
                            {{ episodesTotal(show) }} серий
                        </template>
                        <template v-else>
                            {{ episodesTotal(show) }} серий
                        </template>
                    </div>

                    <div v-if="overview" class="hero-overview">
                        {{ overview }}
                    </div>

                    <div v-if="movie" class="hero-tags">
                        <span v-if="movie.parsed.resolution">{{ movie.parsed.resolution }}</span>
                        <span v-if="movie.parsed.source">{{ movie.parsed.source }}</span>
                        <span v-if="movie.parsed.codec">{{ movie.parsed.codec }}</span>
                    </div>

                    <div class="hero-actions">
                        <button v-if="isMovie" class="btn-primary" @click="playMovie">
                            ▶ Смотреть
                        </button>
                        <button v-if="isMovie && resumeMoviePosition" class="btn-secondary" @click="resumeMovie">
                            ↻ Продолжить
                        </button>

                        <button v-if="show && firstUnwatchedEpisode" class="btn-primary"
                            @click="playEpisode(firstUnwatchedEpisode)">
                            ▶ Смотреть {{ episodeLabel(firstUnwatchedEpisode) }}
                        </button>
                        <button v-if="trailerState !== 'hidden'" class="btn-trailer"
                            :disabled="trailerState === 'loading'" @click="openTrailer">
                            <span v-if="trailerState === 'loading'" class="trailer-spinner" />
                            <img v-else-if="trailerThumb" :src="trailerThumb" alt="" class="trailer-thumb" />
                            <span v-else class="trailer-play-icon">▶</span>
                            <span>{{ trailerState === 'loading' ? 'Загрузка…' : 'Трейлер' }}</span>
                        </button>
                        <button class="btn-youtube" @click="openYoutubeSearch" title="Найти трейлер на YouTube">
                            <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                                <path
                                    d="M23.5 6.2a3 3 0 0 0-2.1-2.1C19.5 3.6 12 3.6 12 3.6s-7.5 0-9.4.5A3 3 0 0 0 .5 6.2C0 8.1 0 12 0 12s0 3.9.5 5.8a3 3 0 0 0 2.1 2.1c1.9.5 9.4.5 9.4.5s7.5 0 9.4-.5a3 3 0 0 0 2.1-2.1c.5-1.9.5-5.8.5-5.8s0-3.9-.5-5.8zM9.6 15.6V8.4l6.2 3.6-6.2 3.6z" />
                            </svg>
                            <span>Найти на YouTube</span>
                        </button>
                    </div>

                    <div v-if="movie" class="hero-path">{{ movie.name }}</div>
                </div>
            </div>
        </div>

        <div v-if="show" class="detail-body">
            <div v-for="season in show.seasons" :key="season.number" class="season">
                <h2>Сезон {{ season.number }}</h2>
                <ul class="episode-list">
                    <li v-for="ep in season.episodes" :key="ep.uid" class="episode" :class="{ watched: ep.watched }">
                        <div class="ep-thumb">
                            <img v-if="stillUrl(ep)" :src="stillUrl(ep)!" :alt="ep.episode_name || ep.name"
                                loading="lazy" />
                            <div v-else class="ep-thumb-placeholder">▶</div>
                        </div>
                        <div class="ep-info">
                            <div class="ep-number">
                                {{ episodeLabel(ep) }}
                                <span v-if="ep.episode_runtime" class="ep-runtime">
                                    · {{ formatRuntime(ep.episode_runtime) }}
                                </span>
                            </div>
                            <div class="ep-name">{{ ep.episode_name || ep.name }}</div>
                        </div>
                        <span v-if="ep.watched" class="ep-watched">✓</span>
                        <button class="ep-play" @click="playEpisode(ep)">▶</button>
                    </li>
                </ul>
            </div>
        </div>

        <button class="detail-close" @click="emit('close')" title="Назад (Esc)">← Назад</button>
    </div>
</template>

<style scoped>
.detail {
    position: relative;
    min-height: 100vh;
    background: #14161a;
}

.detail-hero {
    position: relative;
    min-height: 100vh;
    padding: 2rem 4rem 3rem;
    display: flex;
    align-items: flex-end;
}

.hero-backdrop {
    position: absolute;
    inset: 0;
    overflow: hidden;
    pointer-events: none;
}

.hero-backdrop::after {
    content: '';
    position: absolute;
    inset: 0;
    background: linear-gradient(to bottom,
            rgba(20, 22, 26, 0.15) 0%,
            rgba(20, 22, 26, 0.35) 30%,
            rgba(20, 22, 26, 0.85) 60%,
            #14161a 100%);
}

.hero-image {
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: top center;
    filter: brightness(0.2);
}

.hero-content {
    position: relative;
    z-index: 2;
    display: flex;
    gap: 3rem;
    align-items: flex-end;
    width: 100%;
    max-width: 1600px;
    margin: 0 auto;
}

.hero-poster {
    flex: 0 0 380px;
    aspect-ratio: 2 / 3;
    border-radius: 14px;
    overflow: hidden;
    background: #1e2127;
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.7);
}

.hero-poster img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
}

.poster-placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 100%;
    color: #666;
    font-size: 2rem;
}

.hero-info {
    flex: 1;
    max-width: 900px;
    padding-bottom: 0.5rem;
}

.hero-info h1 {
    margin: 0 0 0.75rem 0;
    font-size: 3rem;
    font-weight: 600;
    line-height: 1.1;
}

.hero-year {
    color: #888;
    font-weight: 400;
    font-size: 2rem;
}

/* LUMI-31: рейтинги */
.hero-ratings {
    display: flex;
    flex-wrap: wrap;
    gap: 0.75rem;
    margin-bottom: 0.75rem;
    font-size: 1.1rem;
}

.rating-item {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    padding: 0.25rem 0.7rem;
    border-radius: 6px;
    background: #2a2e35;
    border: 1px solid #3a3f47;
    color: #e6e6e6;
}

.rating-tmdb {
    color: #ffd166;
}

.rating-kp {
    color: #ff8c00;
}

.rating-imdb {
    color: #f5c518;
}

.rating-loading {
    color: #666;
}

/* LUMI-31: длительность */
.hero-runtime {
    color: #aaa;
    font-size: 1.05rem;
    margin-bottom: 0.75rem;
}

.hero-progress {
    color: #aaa;
    font-size: 1.15rem;
    margin-bottom: 1.25rem;
}

.hero-overview {
    color: #ccc;
    line-height: 1.55;
    font-size: 1.25rem;
    max-width: 820px;
    margin-bottom: 1.25rem;
}

.hero-tags {
    display: flex;
    gap: 0.75rem;
    flex-wrap: wrap;
    margin-bottom: 1.5rem;
}

.hero-tags span {
    background: #2a2e35;
    border: 1px solid #3a3f47;
    padding: 0.35rem 0.75rem;
    border-radius: 4px;
    font-size: 1rem;
    color: #ccc;
}

.hero-path {
    color: #666;
    font-family: monospace;
    word-break: break-all;
    max-width: 720px;
}

.hero-actions {
    display: flex;
    gap: 1rem;
    margin-bottom: 1rem;
}

.btn-primary,
.btn-secondary {
    border: none;
    padding: 0.9rem 1.8rem;
    border-radius: 6px;
    font-size: 1.15rem;
    cursor: pointer;
    transition: background 0.15s ease;
}

.btn-primary {
    background: #4a9eff;
    color: #fff;
}

.btn-primary:hover {
    background: #3a8eef;
}

.btn-secondary {
    background: #2a2e35;
    color: #e6e6e6;
    border: 1px solid #3a3f47;
}

.btn-secondary:hover {
    background: #353a42;
}

.detail-body {
    max-width: 1400px;
    margin: 0 auto;
    padding: 0 4rem 4rem;
}

.season {
    margin-bottom: 2rem;
}

.season h2 {
    margin: 0 0 1rem;
    font-size: 1.2rem;
    color: #ccc;
    font-weight: 500;
}

.episode-list {
    list-style: none;
    padding: 0;
    margin: 0;
}

.episode {
    display: flex;
    align-items: center;
    gap: 1rem;
    padding: 0.6rem 0.75rem;
    border-radius: 6px;
    border-bottom: 1px solid #2a2e35;
    transition: background 0.15s ease;
}

.episode:hover {
    background: #1e2127;
}

.ep-thumb {
    flex: 0 0 120px;
    aspect-ratio: 16 / 9;
    border-radius: 6px;
    overflow: hidden;
    background: #1e2127;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #4a4f58;
    font-size: 1.2rem;
}

.ep-thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
}

.ep-info {
    flex: 1;
    min-width: 0;
}

.ep-number {
    font-weight: 600;
    color: #4a9eff;
    font-family: monospace;
    font-size: 0.85rem;
}

.ep-runtime {
    color: #888;
    font-weight: 400;
    font-family: inherit;
}

.ep-name {
    font-size: 0.9rem;
    color: #ccc;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    margin-top: 0.15rem;
}

.ep-play {
    background: #2a2e35;
    color: #e6e6e6;
    border: 1px solid #3a3f47;
    padding: 0.35rem 0.85rem;
    border-radius: 4px;
    cursor: pointer;
    font-size: 0.9rem;
}

.ep-play:hover {
    background: #353a42;
}

.ep-watched {
    color: #4a9eff;
    font-weight: bold;
    font-size: 1rem;
}

.episode.watched .ep-number {
    color: #4a9eff;
}

.detail-close {
    position: fixed;
    top: 1.5rem;
    left: 1.5rem;
    background: rgba(30, 33, 39, 0.9);
    color: #e6e6e6;
    border: 1px solid #3a3f47;
    padding: 0.5rem 1rem;
    border-radius: 6px;
    cursor: pointer;
    font-size: 0.9rem;
    z-index: 100;
    backdrop-filter: blur(8px);
}

.detail-close:hover {
    background: #2a2e35;
}

.btn-trailer {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    background: #2a2e35;
    color: #e6e6e6;
    border: 1px solid #3a3f47;
    font-size: 1.15rem;
    padding: 0.5rem 1.2rem 0.5rem 0.5rem;
    border-radius: 6px;
    cursor: pointer;
    transition: background 0.15s ease;
}

.btn-trailer:hover:not(:disabled) {
    background: #353a42;
}

.btn-trailer:disabled {
    cursor: default;
    opacity: 0.75;
}

.trailer-thumb {
    width: 112px;
    height: 63px;
    object-fit: cover;
    border-radius: 4px;
    display: block;
}

.trailer-play-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 112px;
    height: 63px;
    border-radius: 4px;
    background: #1e2127;
    color: #4a9eff;
}

.trailer-spinner {
    display: inline-block;
    width: 16px;
    height: 16px;
    margin-left: 0.6rem;
    border: 2px solid #3a3f47;
    border-top-color: #4a9eff;
    border-radius: 50%;
    animation: trailer-spin 0.8s linear infinite;
}

@keyframes trailer-spin {
    to {
        transform: rotate(360deg);
    }
}

.btn-youtube {
    display: inline-flex;
    align-items: center;
    gap: 0.55rem;
    background: #2a2e35;
    color: #e6e6e6;
    border: 1px solid #3a3f47;
    font-size: 1.15rem;
    padding: 0.9rem 1.6rem;
    border-radius: 6px;
    cursor: pointer;
    transition: background 0.15s ease, border-color 0.15s ease;
}

.btn-youtube:hover {
    background: #353a42;
    border-color: #ff0033;
}

.btn-youtube svg {
    color: #ff0033;
    flex-shrink: 0;
}
</style>