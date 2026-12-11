import { queryOptions, skipToken } from '@tanstack/react-query'
import { loadItemAudio, loadSubtitle } from '../title/playback'
import { loadProgress } from './playback'
import { loadContinue, loadDetail, loadEpisode, loadFiles, loadLibrary, loadMore, loadSeason, loadSeries, loadSeriesEpisodes, loadSeriesProgress, loadTitle } from './titleCalls'

/* The queries of movies, series and episodes. An id of `undefined` gives a query that does not run. */

export const titleKeys = { all: ['title'] as const, one: (id: string) => ['title', id] as const }
export const titleQuery = (id: string) => queryOptions({ queryKey: titleKeys.one(id), queryFn: () => loadTitle(id) })

export const progressKeys = { all: ['progress'] as const, item: (id: string | undefined) => ['progress', id] as const }
export const progressQuery = (id: string | undefined) =>
  queryOptions({ queryKey: progressKeys.item(id), queryFn: id ? () => loadProgress(id) : skipToken })

export const seriesProgressKeys = { all: ['series-progress'] as const, series: (id: string | undefined) => ['series-progress', id] as const }
export const seriesProgressQuery = (id: string | undefined) =>
  queryOptions({ queryKey: seriesProgressKeys.series(id), queryFn: id ? () => loadSeriesProgress(id) : skipToken })

export const seriesEpisodesKeys = { all: ['series-episodes'] as const, series: (id: string | undefined) => ['series-episodes', id] as const }
export const seriesEpisodesQuery = (id: string | undefined) =>
  queryOptions({ queryKey: seriesEpisodesKeys.series(id), queryFn: id ? () => loadSeriesEpisodes(id) : skipToken })

/** A series by id, for the name of one that an episode belongs to. */
export const seriesQuery = (id: string | undefined) =>
  queryOptions({ queryKey: [...titleKeys.all, id, 'series'], queryFn: id ? () => loadSeries(id) : skipToken })

/** One season with its credits, for the season details. Under the series' title key, so a refresh of the title also
    refreshes it. */
export const seasonQuery = (seriesId: string, number: number) =>
  queryOptions({ queryKey: [...titleKeys.one(seriesId), 'season', number], queryFn: () => loadSeason(seriesId, number) })

export const episodeKeys = { all: ['episode'] as const, one: (id: string | undefined) => ['episode', id] as const }
export const episodeQuery = (id: string | undefined) =>
  queryOptions({ queryKey: episodeKeys.one(id), queryFn: id ? () => loadEpisode(id) : skipToken })

/** `all` is Home's list; `series` is one series page's copy, to open its season at the one to resume. */
export const continueKeys = { all: ['continue-watching'] as const, series: (id: string) => ['continue-watching', id] as const }
export const continueQuery = () => queryOptions({ queryKey: continueKeys.all, queryFn: () => loadContinue(10, 'high') })
export const seriesResumeQuery = (id: string) => queryOptions({ queryKey: continueKeys.series(id), queryFn: () => loadContinue() })

/** A title's detail for the Home hero. `priority` is only a hint to the network: the answer is the same. */
export const heroArtQuery = ({ kind, id }: { kind: 'movie' | 'series'; id: string }, priority?: RequestPriority) =>
  queryOptions({ queryKey: ['home-hero-art', kind, id], queryFn: () => loadDetail(kind, id, priority), staleTime: 60_000 })

/** The library that a title page names. */
export const oneLibraryKeys = { all: ['library'] as const, one: (id: string) => ['library', id] as const }
export const libraryQuery = (id: string) => queryOptions({ queryKey: oneLibraryKeys.one(id), queryFn: () => loadLibrary(id) })

/** Other titles of a library, for the shelf under a movie. */
export const moreTitlesQuery = (libraryId: string) => queryOptions({ queryKey: ['more-titles', libraryId], queryFn: () => loadMore(libraryId) })

/** An item's files and kind, for the player: the menus read the files, an error message reads the kind. No retry, even
    when the server does not answer: the stream waits for this query to end, and it starts without the files. */
export const filesQuery = (id: string) => queryOptions({ queryKey: ['files', id], queryFn: () => loadFiles(id), retry: false, staleTime: Infinity })

export const itemSubtitleKeys = { one: (id: string) => ['item-subtitle', id] as const }
export const itemSubtitleQuery = (id: string) => queryOptions({ queryKey: itemSubtitleKeys.one(id), queryFn: () => loadSubtitle(id) })

export const itemAudioKeys = { one: (id: string) => ['item-audio', id] as const }
export const itemAudioQuery = (id: string) => queryOptions({ queryKey: itemAudioKeys.one(id), queryFn: () => loadItemAudio(id) })
