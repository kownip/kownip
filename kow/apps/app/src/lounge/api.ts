// The lounge calls to moss and this device's id. The socket itself is in socket.ts.
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ApiError, getConfig, request, type components } from '@kow/shared'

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

export const LOUNGE_KEYS = { list: ['lounges'], current: ['lounge-current'] } as const

/** The rooms this user may join. Refreshed when the window gets focus, so a room that started meanwhile shows up. */
export const useLoungeList = (enabled = true) =>
  useQuery({ queryKey: LOUNGE_KEYS.list, queryFn: listLounges, enabled, staleTime: 15_000, refetchOnWindowFocus: true, retry: false })

/** The room this user is a member of, or null. */
export const useCurrentLounge = (enabled = true) =>
  useQuery({ queryKey: LOUNGE_KEYS.current, queryFn: currentLounge, enabled, staleTime: 15_000, refetchOnWindowFocus: true, retry: false })

/** The users a host can invite, with whether each can open the room's title. Only a host-like member gets an answer. */
export const useInvitable = (roomId: string | undefined) =>
  useQuery({
    queryKey: ['lounge-invitable', roomId],
    queryFn: () => request<{ items: LoungeInvitable[] }>(`/api/v1/lounges/${encodeURIComponent(roomId!)}/invitable`).then((r) => r.items),
    enabled: !!roomId, staleTime: 5_000, retry: false,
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
  useQuery({ queryKey: ['lounge-item-title', String(id)], queryFn: () => itemTitle(String(id)), enabled: id !== undefined, staleTime: 60_000, retry: false })

export function useCreateLounge() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: createLounge,
    onSuccess: () => Promise.all([client.invalidateQueries({ queryKey: LOUNGE_KEYS.list }), client.invalidateQueries({ queryKey: LOUNGE_KEYS.current })]),
  })
}

/** Call after a join or a leave: both lists change. */
export function useRefreshLounges() {
  const client = useQueryClient()
  return () => Promise.all([client.invalidateQueries({ queryKey: LOUNGE_KEYS.list }), client.invalidateQueries({ queryKey: LOUNGE_KEYS.current })])
}

const DEVICE_KEY = 'kow.lounge.device'

/** A random id for this browser, made once and kept. Moss keys a member on the user and this id. */
export function deviceId(): string {
  try {
    const saved = localStorage.getItem(DEVICE_KEY)
    if (saved) return saved
  } catch {
    // storage blocked: a new id for this page load
  }
  const id = crypto.randomUUID()
  try {
    localStorage.setItem(DEVICE_KEY, id)
  } catch {
    // keep the id in memory only
  }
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
