/* Skip segments in the portal: a file's segments and every source's candidates, the admin edits, what detection reads
   (scope), and "detect now". */
import { queryOptions, skipToken, useIsMutating, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { api, isActiveState, searchCatalog, type ApiAnswer, type ApiBody, type components } from '@kow/shared'
import { loadFiles, loadSeries } from '../../../queries/titleCalls'
import { useJob } from './jobs'

type S = components['schemas']
export type SegmentFile = S['SegmentFile']
export type AdminSegment = S['AdminSegment']
export type SegmentCandidate = S['SegmentCandidate']
export type SegmentKind = S['SegmentKind']
export type SegmentSource = S['SegmentSource']
export type SegmentLibraryScope = S['SegmentLibraryScope']
export type SegmentSeriesScope = S['SegmentSeriesScope']
/** One span of a hand edit. An empty list hides the kind. */
export type SegmentSpan = ApiBody<'put', '/api/v1/admin/segments/files/{id}/{kind}'>['spans'][number]
export type SegmentScope = ApiAnswer<'get', '/api/v1/admin/segments/scope'>
export type DetectTarget = ApiBody<'post', '/api/v1/admin/segments/detect'>

export const segmentKeys = {
  all: ['segments'] as const,
  file: (id: string | undefined) => ['segments', 'file', id] as const,
  series: (id: string | undefined) => ['segments', 'series', id] as const,
  scope: ['segments', 'scope'] as const,
}

const fileQuery = (id: string | undefined) =>
  queryOptions({ queryKey: segmentKeys.file(id), queryFn: id ? () => api.get('/api/v1/admin/segments/files/{id}', { path: { id } }) : skipToken })
const seriesSegmentsQuery = (id: string | undefined) =>
  queryOptions({ queryKey: segmentKeys.series(id), queryFn: id ? () => api.get('/api/v1/admin/segments/series/{id}', { path: { id } }) : skipToken })
const scopeQuery = () => queryOptions({ queryKey: segmentKeys.scope, queryFn: () => api.get('/api/v1/admin/segments/scope') })

export function useSegmentFile(id: string | undefined) {
  return useQuery(fileQuery(id))
}

/** Every probed episode file of a series, with its segments. */
export function useSegmentSeries(id: string | undefined) {
  return useQuery(seriesSegmentsQuery(id))
}

/** A series' name and seasons, for the headings. */
export const seriesInfoQuery = (id: string | undefined) =>
  queryOptions({ queryKey: ['segments', 'series-info', id], queryFn: id ? () => loadSeries(id) : skipToken, staleTime: 60_000 })

export function useSeriesInfo(id: string | undefined) {
  return useQuery(seriesInfoQuery(id))
}

/** A movie's or episode's files, to open a movie's file. */
export function useItemFiles(id: string | undefined) {
  return useQuery({ queryKey: ['segments', 'item-files', id], queryFn: id ? () => loadFiles(id) : skipToken, staleTime: 60_000 })
}

/** Series and movies whose name matches `q`. */
export function useSegmentTitleSearch(q: string) {
  return useQuery({
    queryKey: ['segments', 'title-search', q],
    queryFn: q ? () => searchCatalog({ q, kinds: ['series', 'movie'], limit: 8 }) : skipToken,
    placeholderData: (previous) => previous,
    retry: false,
  })
}

/** A change to one file. Each answers with the whole file, which replaces the cache. */
export type FileChange =
  | { op: 'set'; kind: SegmentKind; spans: SegmentSpan[] }
  | { op: 'lock'; kind: SegmentKind }
  | { op: 'delete'; kind: SegmentKind }
  | { op: 'resolve' }

const changeFile = (id: string, c: FileChange) => {
  switch (c.op) {
    case 'set': return api.put('/api/v1/admin/segments/files/{id}/{kind}', { path: { id, kind: c.kind }, body: { spans: c.spans } })
    case 'lock': return api.post('/api/v1/admin/segments/files/{id}/{kind}/lock', { path: { id, kind: c.kind } })
    case 'delete': return api.delete('/api/v1/admin/segments/files/{id}/{kind}', { path: { id, kind: c.kind } })
    case 'resolve': return api.post('/api/v1/admin/segments/files/{id}/resolve', { path: { id } })
  }
}

const changeKey = (id: string) => ['segments', 'change', id] as const

/** Changes one file. The answer replaces the cached file. Every change to a file shares a key: the page holds further
    changes while one runs (useFileChanging), and each settles by reading the file again, so answers that land out of
    order cannot leave an older one in the cache. */
export function useChangeSegmentFile(id: string) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationKey: changeKey(id),
    mutationFn: (c: FileChange) => changeFile(id, c),
    onSuccess: (file) => {
      queryClient.setQueryData(segmentKeys.file(id), file)
      // A series view lists this file too.
      void queryClient.invalidateQueries({ queryKey: ['segments', 'series'] })
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: segmentKeys.file(id) }),
  })
}

/** True while any change to the file runs, from any part of the page. */
export function useFileChanging(id: string) {
  return useIsMutating({ mutationKey: changeKey(id) }) > 0
}

export function useSegmentScope() {
  return useQuery(scopeQuery())
}

export function useSetLibraryScope() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ libraryId, ...body }: { libraryId: string } & ApiBody<'put', '/api/v1/admin/segments/scope/libraries/{id}'>) =>
      api.put('/api/v1/admin/segments/scope/libraries/{id}', { path: { id: libraryId }, body }),
    // The answer shows at once; the whole scope is read again after, as moss may change more than this row.
    onSuccess: (lib) => {
      queryClient.setQueryData<SegmentScope>(segmentKeys.scope, (old) =>
        old && { ...old, libraries: old.libraries.map((l) => (l.library_id === lib.library_id ? lib : l)) })
      return queryClient.invalidateQueries({ queryKey: segmentKeys.scope })
    },
  })
}

/** `include` null clears the series' rule: its library decides again. */
export function useSetSeriesScope() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ seriesId, include }: { seriesId: string; include: boolean | null }) =>
      api.put('/api/v1/admin/segments/scope/series/{id}', { path: { id: seriesId }, body: { include } }),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: segmentKeys.scope }),
  })
}

/** Reads a series, a season, a movie or a file now. Answers with the job. The job is followed like any job (the event
    stream reads it again on a change; it is polled only while the stream is down), and when it ends the segment views
    are read again, so the new times show without a reload. */
export function useDetectSegments() {
  const queryClient = useQueryClient()
  const [jobId, setJobId] = useState<string>()
  const state = useJob(jobId).data?.state
  const refreshed = useRef<string>(undefined)
  useEffect(() => {
    if (!jobId || !state || isActiveState(state) || refreshed.current === jobId) return
    refreshed.current = jobId
    void queryClient.invalidateQueries({ predicate: ({ queryKey: [head, part] }) => head === 'segments' && (part === 'file' || part === 'series' || part === 'scope') })
  }, [jobId, state, queryClient])
  return useMutation({
    mutationFn: (body: DetectTarget) => api.post('/api/v1/admin/segments/detect', { body }),
    onSuccess: (res) => { refreshed.current = undefined; setJobId(res.job_id) },
  })
}
