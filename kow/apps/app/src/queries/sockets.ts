import { apiUrl, getConfig } from '@kow/shared'

/** The `ws:` or `wss:` address of a socket route. The scheme follows the API base (or the page when the base is empty). */
export function socketUrl(path: string, base = getConfig().apiBase, page: Pick<Location, 'protocol' | 'host'> = location): string {
  const origin = base ? new URL(base, `${page.protocol}//${page.host}`) : new URL(`${page.protocol}//${page.host}`)
  const scheme = origin.protocol === 'https:' || origin.protocol === 'wss:' ? 'wss:' : 'ws:'
  const prefix = origin.pathname.replace(/\/+$/, '')
  return `${scheme}//${origin.host}${prefix}${path}`
}

/** The event stream (`connectEvents`): which rows changed, for the signed-in user. */
export const eventsSocketUrl = (base?: string, page?: Pick<Location, 'protocol' | 'host'>) => socketUrl(apiUrl('/api/v1/events'), base, page)
