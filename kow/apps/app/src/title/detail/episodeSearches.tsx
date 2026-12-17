import { useState } from 'react'
import { SearchIcon, UserIcon, type MenuEntry } from '@kow/shared'
import { type Monitoring } from '../Monitoring'
import { episodeTarget, useEpisodeSearch } from '../searches'
import { searchEpisodeReleases } from '../../queries/releases'
import { ReleaseSearch } from '../ReleaseSearch'
import { type EpisodeListItem, type Series } from './model'

/** Entries after a divider, or nothing when there are none. */
export const withSeparator = (entries: MenuEntry[]): MenuEntry[] => (entries.length ? ['separator', ...entries] : [])

/** Menu groups in order, with a separator between the ones that are not empty. */
export const menuGroups = (...groups: MenuEntry[][]): MenuEntry[] => groups.filter((g) => g.length).flatMap((g, i) => (i ? ['separator' as const, ...g] : g))

/** The two searches as menu entries. Manual Search opens a dialog, so it ends in an ellipsis. */
const searchEntries = (automatic: () => void, manual: () => void, searching = false): MenuEntry[] => [
  searching
    ? { key: 'Search', label: 'Searching…', icon: <SearchIcon />, onSelect: automatic, disabled: true }
    : { key: 'Search', label: 'Search', icon: <SearchIcon />, onSelect: automatic },
  { label: 'Manual Search', icon: <UserIcon />, onSelect: manual },
]

/** An administrator's searches for one episode (Search and Manual Search), and the Manual Search dialog,
    which the caller renders. An episode moss has no id for (and anyone but an administrator) gets no entries. */
export function useEpisodeSearches(series: Series, monitoring: Monitoring) {
  const search = useEpisodeSearch()
  const [manual, setManual] = useState<{ ep: EpisodeListItem; id: string }>()
  /** The episodes whose Search is running: their entry reads "Searching…" and cannot be chosen again, and their row shows
      a Searching lane until moss answers. */
  const [running, setRunning] = useState<ReadonlySet<string>>(new Set())
  const automatic = (id: string, label: string) => {
    if (running.has(id)) return
    setRunning((now) => new Set(now).add(id))
    void search(id, label).finally(() => setRunning((now) => { const next = new Set(now); next.delete(id); return next }))
  }
  const place = (ep: EpisodeListItem) => (ep.season_number === 0 ? `Special ${ep.number}` : `S${ep.season_number} E${ep.number}`)
  const entries = (ep: EpisodeListItem): MenuEntry[] => {
    if (!monitoring.on) return []
    const id = ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id
    if (!id) return []
    return searchEntries(() => automatic(id, place(ep)), () => setManual({ ep, id }), running.has(id))
  }
  /** Opens Manual Search for the episode, or undefined when it cannot (see `entries`). */
  const choose = (ep: EpisodeListItem) => {
    const id = monitoring.on ? ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id : undefined
    return id ? () => setManual({ ep, id }) : undefined
  }
  const dialog = manual && (
    <ReleaseSearch what={`${series.title} · ${place(manual.ep)}${manual.ep.title ? ` · ${manual.ep.title}` : ''}`} queryKey={['episode', manual.id]}
      load={(refresh) => searchEpisodeReleases(manual.id, refresh)} target={episodeTarget(series, { ...manual.ep, id: manual.id })} onClose={() => setManual(undefined)} />
  )
  /** Whether the episode's Search is running. */
  const searching = (ep: EpisodeListItem) => {
    const id = ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id
    return !!id && running.has(id)
  }
  /** Starts the episode's automatic Search, or undefined when it cannot (see `entries`). */
  const run = (ep: EpisodeListItem) => {
    const id = monitoring.on ? ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id : undefined
    return id ? () => automatic(id, place(ep)) : undefined
  }
  return { entries, choose, run, searching, dialog }
}
