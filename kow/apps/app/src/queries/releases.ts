import { api, type components } from '@kow/shared'

/* An administrator's searches for a title, and the grab of a release they find. */

type S = components['schemas']
export type EpisodeSearchResult = S['EpisodeSearchResult']
export type FoundRelease = S['FoundRelease']
export type ReleaseSearchResult = S['ReleaseSearchResult']
export type GrabInput = S['GrabInput']
export type GrabTarget = S['GrabTarget']

/** Shown on an indexer or client whose saved key or password moss cannot open. */
export const SECRET_UNREADABLE_TEXT = "The saved key can't be read. Enter it again."
const ADDRESS_REFUSED_TEXT = "The indexer's address is on your own network, or it changed. Save or test the indexer again."

/** An indexer failure in plain words. moss's message for `address_refused` is technical, so it is replaced. */
export const indexerErrorText = (e: { code: string; message: string }) => (e.code === 'address_refused' ? ADDRESS_REFUSED_TEXT : e.message)

/** Why a search did not ask an indexer. An unreadable key gets the same words as the indexer's own card. */
export const skippedText = (s: { reason: string; message: string }) => (s.reason === 'secret_unreadable' ? SECRET_UNREADABLE_TEXT : s.message)

/** Searches ask every indexer and can take a while, so they wait longer than the usual request. */
export const SEARCH_TIMEOUT_MS = 180_000

/** Starts the job that searches for a movie, or for the monitored episodes of a series. */
export const searchTitle = (kind: 'movie' | 'series', id: string) =>
  api.post(kind === 'series' ? '/api/v1/admin/series/{id}/search' : '/api/v1/admin/movies/{id}/search', { path: { id } })
/** Searches for an episode, grabs the best release, and answers when that is done. */
export const searchEpisode = (id: string) => api.post('/api/v1/admin/episodes/{id}/search', { path: { id }, timeoutMs: SEARCH_TIMEOUT_MS })

/** `refresh` asks every indexer again instead of answering from moss's cache (60 minutes). Without it there is no body. */
const refreshBody = (refresh: boolean) => (refresh ? { refresh: true } : undefined)
/** Manual Search for an episode. */
export const searchEpisodeReleases = (id: string, refresh = false) =>
  api.post('/api/v1/admin/episodes/{id}/release-search', { path: { id }, body: refreshBody(refresh), timeoutMs: SEARCH_TIMEOUT_MS })
export const searchMovieReleases = (id: string, refresh = false) =>
  api.post('/api/v1/admin/movies/{id}/release-search', { path: { id }, body: refreshBody(refresh), timeoutMs: SEARCH_TIMEOUT_MS })

export const createGrab = (body: GrabInput) => api.post('/api/v1/admin/grabs', { body })
