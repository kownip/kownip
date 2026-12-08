// The lounge calls to moss and this device's id. The socket itself is in socket.ts.
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { markOld } from '../changed'
import { ApiError, defineTextKey, getConfig, posterSrc, readStored, request, writeStored, type components } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

export type LoungeListEntry = components['schemas']['LoungeListEntry']
export type LoungePreview = components['schemas']['LoungePreview']
export type LoungeCurrent = components['schemas']['LoungeCurrent']
export type LoungeCreated = components['schemas']['LoungeCreated']
export type LoungeInvitable = components['schemas']['LoungeInvitable']
export type LoungeItemRef = components['schemas']['LoungeItemRef']

export const listLounges = () => request<{ items: LoungeListEntry[] }>('/api/v1/lounges').then((r) => r.items)

/** The caller's room, or null when they are in none (moss answers 404 `not_found`). */
export async function currentLounge(): Promise<LoungeCurrent | null> {
  try {
    return await request<LoungeCurrent>('/api/v1/lounges/current')
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return null
    throw err
  }
}

/** The code is read without regard to case, dashes or spaces: send what was typed, trimmed. */
export const previewLounge = (code: string) =>
  request<LoungePreview>(`/api/v1/lounges/by-code/${encodeURIComponent(code.trim())}`)

export const createLounge = (body: components['schemas']['LoungeCreate']) =>
  request<LoungeCreated>('/api/v1/lounges', { method: 'POST', body })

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
    queryFn: () => request<{ items: LoungeInvitable[] }>(`/api/v1/lounges/${encodeURIComponent(roomId!)}/invitable`).then((r) => r.items),
    enabled: !!roomId, staleTime: 5_000,
  })

/** The title of an item by id (a movie, else an episode), for the question about sharing it. Undefined until loaded. */
async function itemTitle(id: string): Promise<string> {
  const path = encodeURIComponent(id)
  try {
    return (await request<{ title: string }>(`/api/v1/movies/${path}`)).title
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return (await request<{ title: string }>(`/api/v1/episodes/${path}`)).title
    throw err
  }
}

export const useItemTitle = (id: string | number | undefined) =>
  useQuery({ queryKey: ['lounge-item-title', String(id)], queryFn: () => itemTitle(String(id)), enabled: id !== undefined, staleTime: 60_000 })

/** What the room's widgets show of its title: pictures to try in order, and the length of the room's file. `stills`: the
    episode still, then the show's backdrop and poster (the Now Playing card). `posters`: the poster first (the pill). */
export interface RoomItem { stills: string[]; posters: string[]; durationMs?: number }

type Files = { files: { id: string; duration_ms?: number }[] }
type MovieInfo = Files & { runtime_s: number; backdrop_url?: string; poster_url?: string }
type EpisodeInfo = Files & { runtime_s: number; series_id: string; thumb_url?: string }

async function roomItem(id: string, kind: string | undefined, fileId: string | null): Promise<RoomItem> {
  const path = encodeURIComponent(id)
  const base = getConfig().apiBase
  const length = (info: Files & { runtime_s: number }) => {
    const file = info.files.find((f) => f.id === fileId) ?? info.files[0]
    return file?.duration_ms ?? (info.runtime_s ? info.runtime_s * 1000 : undefined)
  }
  const pics = (urls: (string | undefined)[]) => urls.map((u) => posterSrc(u, base)).filter((u): u is string => !!u)
  const episode = async () => {
    const e = await request<EpisodeInfo>(`/api/v1/episodes/${path}`)
    const series = `/images/series/${encodeURIComponent(e.series_id)}`
    return { stills: pics([e.thumb_url, `${series}/backdrop`, `${series}/poster`]), posters: pics([`${series}/poster`, `${series}/backdrop`, e.thumb_url]), durationMs: length(e) }
  }
  if (kind === 'episode') return episode()
  try {
    const m = await request<MovieInfo>(`/api/v1/movies/${path}`)
    return { stills: pics([m.backdrop_url, m.poster_url]), posters: pics([m.poster_url, m.backdrop_url]), durationMs: length(m) }
  } catch (err) {
    if (kind !== 'movie' && err instanceof ApiError && err.status === 404) return episode()
    throw err
  }
}

export const useRoomItem = (id: string | number | null | undefined, kind: string | undefined, fileId: string | number | null | undefined) =>
  useQuery({
    queryKey: ['lounge-item', String(id), kind, fileId == null ? null : String(fileId)],
    queryFn: () => roomItem(String(id), kind, fileId == null ? null : String(fileId)),
    enabled: id != null, staleTime: 5 * 60_000,
  })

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

/** A random id for this browser, as plain text. */
const DEVICE = defineTextKey(APP_KEYS.loungeDevice, '', (v) => v || undefined, (id) => id)

/** A random UUID. `crypto.randomUUID` exists only in a secure context (HTTPS or localhost), and kownip is often opened
    over plain HTTP on a LAN address, so build one from `getRandomValues`, which works everywhere. */
function randomId(): string {
  const b = crypto.getRandomValues(new Uint8Array(16))
  b[6] = (b[6]! & 0x0f) | 0x40 // version 4
  b[8] = (b[8]! & 0x3f) | 0x80 // RFC 4122 variant
  const h = Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('')
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`
}

/** A random id for this browser, made once and kept. Moss keys a member on the user and this id. */
export function deviceId(): string {
  const saved = readStored(DEVICE)
  if (saved) return saved
  const id = randomId()
  writeStored(DEVICE, id)
  return id
}

/** The socket address of a room. The scheme follows the API base (or the page when the base is empty). */
export function loungeSocketUrl(id: string, code?: string, base = getConfig().apiBase, page: Pick<Location, 'protocol' | 'host'> = location): string {
  const origin = base ? new URL(base, `${page.protocol}//${page.host}`) : new URL(`${page.protocol}//${page.host}`)
  const scheme = origin.protocol === 'https:' || origin.protocol === 'wss:' ? 'wss:' : 'ws:'
  const prefix = origin.pathname.replace(/\/+$/, '')
  const query = code ? `?code=${encodeURIComponent(code)}` : ''
  return `${scheme}//${origin.host}${prefix}/api/v1/lounges/${encodeURIComponent(id)}/ws${query}`
}
