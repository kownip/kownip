// The Lounge Room calls to moss. The socket itself is in lounge/socket.ts.
import { skipToken, useMutation, useQueries, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { markOld } from '../changed'
import { socketUrl } from './sockets'
import { api, apiUrl, getConfig, imageWidthFor, on404, posterSrc, type components } from '@kow/shared'
import { loadEpisode, loadItem, loadMovie, loadSeries, type Episode, type Movie } from './titleCalls'

export type LoungeListEntry = components['schemas']['LoungeListEntry']
export type LoungeInvitable = components['schemas']['LoungeInvitable']
export type LoungeItemRef = components['schemas']['LoungeItemRef']

export const listLounges = () => api.get('/api/v1/lounges').then((r) => r.items)

/** The caller's room, or null when they are in none (moss answers 404 `not_found`). */
export const currentLounge = () => api.get('/api/v1/lounges/current').catch(on404(null))

/** The code is read without regard to case, dashes or spaces: send what was typed, trimmed. */
export const previewLounge = (code: string) => api.get('/api/v1/lounges/by-code/{code}', { path: { code: code.trim() } })

export const createLounge = (body: components['schemas']['LoungeCreate']) => api.post('/api/v1/lounges', { body })

export const LOUNGE_KEYS = { list: ['lounges'], current: ['lounge-current'], preview: ['lounge-preview'], invitable: ['lounge-invitable'] } as const

/** The rooms this user may join. Refreshed when the window gets focus, so a room that started meanwhile shows up. */
export const useLoungeList = (enabled = true) =>
  useQuery({ queryKey: LOUNGE_KEYS.list, queryFn: listLounges, enabled, staleTime: 15_000, refetchOnWindowFocus: true })

/** The room this user is a member of, or null. */
export const useCurrentLounge = (enabled = true) =>
  useQuery({ queryKey: LOUNGE_KEYS.current, queryFn: currentLounge, enabled, staleTime: 15_000, refetchOnWindowFocus: true })

/** The users a host can invite, with whether each can open the room's title. Only a host-like member gets an answer. */
export const useInvitable = (roomId: string | undefined) =>
  useQuery({
    queryKey: [...LOUNGE_KEYS.invitable, roomId],
    queryFn: roomId ? () => api.get('/api/v1/lounges/{id}/invitable', { path: { id: roomId } }).then((r) => r.items) : skipToken,
    staleTime: 5_000,
  })

/** The title of an item by id (a movie, else an episode), for the question about sharing it. Undefined until loaded. */
async function itemTitle(id: string): Promise<string> {
  const item = await loadItem(id)
  return item.kind === 'movie' ? item.movie.title : item.episode.title
}

export const useItemTitle = (id: string | number | undefined) =>
  useQuery({ queryKey: ['lounge-item-title', String(id)], queryFn: () => itemTitle(String(id)), enabled: id !== undefined, staleTime: 60_000 })

/** What the room's widgets show of its title: pictures to try in order, and the length of the room's file. `stills`: the
    episode still, then the show's backdrop and poster (the Now Playing card). `posters`: the poster first (the pill). */
export interface RoomItem { stills: string[]; posters: string[]; durationMs?: number }

async function roomItem(id: string, kind: string | undefined, fileId: string | null): Promise<RoomItem> {
  const base = getConfig().apiBase
  const length = (info: Movie | Episode) => {
    const file = info.files.find((f) => f.id === fileId) ?? info.files[0]
    return file?.duration_ms ?? (info.runtime_s ? info.runtime_s * 1000 : undefined)
  }
  const width = imageWidthFor(120) // the widest place a room's picture is drawn
  const pics = (urls: (string | undefined)[]) => urls.map((u) => posterSrc(u, base, width)).filter((u): u is string => !!u)
  const ofMovie = (m: Movie) => ({ stills: pics([m.backdrop_url, m.poster_url]), posters: pics([m.poster_url, m.backdrop_url]), durationMs: length(m) })
  const ofEpisode = (e: Episode) => {
    const series = `/images/series/${encodeURIComponent(e.series_id)}`
    return { stills: pics([e.thumb_url, `${series}/backdrop`, `${series}/poster`]), posters: pics([`${series}/poster`, `${series}/backdrop`, e.thumb_url]), durationMs: length(e) }
  }
  if (kind === 'episode') return ofEpisode(await loadEpisode(id))
  if (kind === 'movie') return ofMovie(await loadMovie(id))
  const item = await loadItem(id)
  return item.kind === 'movie' ? ofMovie(item.movie) : ofEpisode(item.episode)
}

export const useRoomItem = (id: string | number | null | undefined, kind: string | undefined, fileId: string | number | null | undefined) =>
  useQuery({
    queryKey: ['lounge-item', String(id), kind, fileId == null ? null : String(fileId)],
    queryFn: () => roomItem(String(id), kind, fileId == null ? null : String(fileId)),
    enabled: id != null, staleTime: 5 * 60_000,
  })

/** What a queue card shows of a title: its name, a second line (an episode's number and name) and pictures to try in order. */
export interface QueueCard { title: string; sub?: string; srcs: string[] }

async function queueCard(id: string): Promise<QueueCard> {
  const base = getConfig().apiBase
  const width = imageWidthFor(160)
  const pics = (urls: (string | undefined)[]) => urls.map((u) => posterSrc(u, base, width)).filter((u): u is string => !!u)
  const item = await loadItem(id)
  if (item.kind === 'movie') {
    const m = item.movie
    return { title: m.title, sub: m.year ? String(m.year) : undefined, srcs: pics([m.backdrop_url, m.poster_url]) }
  }
  const e = item.episode
  const series = `/images/series/${encodeURIComponent(e.series_id)}`
  const show = await loadSeries(e.series_id).then((s) => s.title, () => undefined)
  const number = typeof e.number === 'number' ? `E${e.number}` : undefined
  return {
    title: show ?? e.title,
    sub: show ? [number, e.title].filter(Boolean).join(' \u00b7 ') : number,
    srcs: pics([e.thumb_url, `${series}/backdrop`, `${series}/poster`]),
  }
}

export const useQueueCard = (id: string | number | null | undefined) =>
  useQuery({ queryKey: ['lounge-queue-card', String(id)], queryFn: () => queueCard(String(id)), enabled: id != null, staleTime: 5 * 60_000 })

/** `useQueueCard` for several titles at once (the host's list of requests). */
export const useQueueCards = (ids: (string | number)[]) =>
  useQueries({ queries: ids.map((id) => ({ queryKey: ['lounge-queue-card', String(id)], queryFn: () => queueCard(String(id)), staleTime: 5 * 60_000 })) }).map((q) => q.data)

function refreshLounges(client: QueryClient) {
  markOld(client, LOUNGE_KEYS.preview)
  return Promise.all([client.invalidateQueries({ queryKey: LOUNGE_KEYS.list }), client.invalidateQueries({ queryKey: LOUNGE_KEYS.current })])
}

export function useCreateLounge() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: createLounge,
    onSuccess: () => refreshLounges(client),
  })
}

/** Call after a join or a leave: the lists and the room's preview change. */
export function useRefreshLounges() {
  const client = useQueryClient()
  return () => refreshLounges(client)
}

/** The socket address of a room. The scheme follows the API base (or the page when the base is empty). */
export const loungeSocketUrl = (id: string, code?: string, base?: string, page?: Pick<Location, 'protocol' | 'host'>): string =>
  socketUrl(apiUrl('/api/v1/lounges/{id}/ws', { path: { id }, query: { code: code || undefined } }), base, page)
