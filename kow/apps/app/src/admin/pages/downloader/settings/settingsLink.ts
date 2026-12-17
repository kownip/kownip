import { useCallback } from 'react'
import { useSearchParams } from 'react-router'

/** The sections of the Downloader's settings, in the order of the rail. */
export const SECTIONS = ['general', 'servers', 'downloads', 'streaming', 'torrent'] as const
export type SectionId = (typeof SECTIONS)[number]

export const isSection = (value: string | null): value is SectionId => SECTIONS.some((s) => s === value)

/** The address of the settings, for a page that sends someone there (Clients): `server` is a client's id, or `new` for a
    form that adds one; `demand` makes that new server, or the new torrent client, an on-demand one. */
export function settingsPath(section: SectionId, options: { server?: string; demand?: boolean } = {}): string {
  const params = new URLSearchParams({ settings: section })
  if (options.server) params.set('server', options.server)
  if (options.demand) params.set('demand', '1')
  return `/download/downloader?${params}`
}

/** The settings dialog is open while the address says `?settings=<section>`; `&server=<client id>` (or `new`) opens the
    server's form in the Servers section. The dialog changes the address in place, so Back leaves the page. */
export function useSettingsLink() {
  const [params, setParams] = useSearchParams()
  const raw = params.get('settings')
  const section = isSection(raw) ? raw : null
  const server = params.get('server')
  const update = useCallback((change: (next: URLSearchParams) => void) => setParams((p) => {
    const next = new URLSearchParams(p)
    change(next)
    return next
  }, { replace: true }), [setParams])
  return {
    section,
    server,
    demand: params.get('demand') === '1',
    /** Opens the dialog on `to`, or moves it to that section. */
    open: useCallback((to: SectionId = 'general') => update((p) => p.set('settings', to)), [update]),
    /** Opens the form of a server, or of a new one (`new`); `null` goes back to the list. */
    editServer: useCallback((id: string | null) => update((p) => {
      if (id) p.set('server', id)
      else { p.delete('server'); p.delete('demand') }
    }), [update]),
    close: useCallback(() => update((p) => { p.delete('settings'); p.delete('server'); p.delete('demand') }), [update]),
  }
}
