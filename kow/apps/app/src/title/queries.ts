import { queryOptions, skipToken } from '@tanstack/react-query'
import { loadContinue, loadEpisode, loadSeriesEpisodes, loadSeriesProgress, loadTitle } from './api'
import { loadItemAudio, loadProgress, loadSubtitle } from './playback'

/* The title page's queries. An id of `undefined` gives a query that does not run. */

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

export const episodeKeys = { all: ['episode'] as const, one: (id: string | undefined) => ['episode', id] as const }
export const episodeQuery = (id: string | undefined) =>
  queryOptions({ queryKey: episodeKeys.one(id), queryFn: id ? () => loadEpisode(id) : skipToken })

/** `all` is Home's list; `series` is one series page's copy, to open its season at the one to resume. */
export const continueKeys = { all: ['continue-watching'] as const, series: (id: string) => ['continue-watching', id] as const }
export const seriesResumeQuery = (id: string) => queryOptions({ queryKey: continueKeys.series(id), queryFn: () => loadContinue() })

export const itemSubtitleKeys = { one: (id: string) => ['item-subtitle', id] as const }
export const itemSubtitleQuery = (id: string) => queryOptions({ queryKey: itemSubtitleKeys.one(id), queryFn: () => loadSubtitle(id) })

export const itemAudioKeys = { one: (id: string) => ['item-audio', id] as const }
export const itemAudioQuery = (id: string) => queryOptions({ queryKey: itemAudioKeys.one(id), queryFn: () => loadItemAudio(id) })
