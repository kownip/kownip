import { useMemo, useState, type ReactNode } from 'react'
import { CalendarIcon, ChevronIcon, Drawer, FilterIcon, Menu, Select, TextInput, type MenuEntry } from '@kow/shared'
import { useLibraries } from '../../api/queries/libraries'
import { useUsers } from '../../api/queries/users'
import { RANGES, RANGE_MENU_LABEL, dateText, momentText, parseDay, zoneChoices, zoneName, zonePlace } from './insightsModel'
import type { InsightsView } from './useInsightsView'

/** One choice of a filter menu, ticked when it is the current one. */
export const choice = (label: string, checked: boolean, onSelect: () => void): MenuEntry => ({ label, checked, onSelect })

/** "Nov 1 – Nov 30, 2026" for the days of a Custom range. */
function daysLabel(from: string, to: string) {
  const day = (d: string) => new Date(`${d}T12:00:00Z`)
  const short = (d: string) => day(d).toLocaleDateString(undefined, { month: 'short', day: 'numeric', timeZone: 'UTC' })
  return from === to ? dateText(day(from).toISOString(), 'UTC') : `${short(from)} – ${dateText(day(to).toISOString(), 'UTC')}`
}

/** The range of the page, in the page header: one button that names the range ("Last 30 days"), and a menu with the
    presets, Custom range, and the time zone that cuts the days. The menu's foot says which moments the range covers.
    A Custom range and a time zone outside the menu's short list are set in `RangeDetails`, next to the header. */
export function RangeMenu({ view }: { view: InsightsView }) {
  const { range, chooseRange, fromDay, toDay, tz, browser, set, filters, setZonePicker } = view
  const label = range === 'custom' ? daysLabel(fromDay, toDay) : RANGE_MENU_LABEL[range]
  const short = range === '24h' ? (iso: string) => momentText(iso, tz) : (iso: string) => dateText(iso, tz)
  const covers = `${filters.from ? short(filters.from) : 'The start'} to ${filters.to ? short(filters.to) : 'now'}`
  const items: MenuEntry[] = [
    ...RANGES.filter((r) => r !== 'custom').map((r) => choice(RANGE_MENU_LABEL[r], r === range, () => chooseRange(r))),
    choice('Custom range…', range === 'custom', () => chooseRange('custom')),
    { group: 'Time zone' },
    choice(`This browser (${zonePlace(browser)})`, tz === browser, () => { set('tz', null); setZonePicker(false) }),
    ...(browser === 'UTC' ? [] : [choice('UTC', tz === 'UTC', () => { set('tz', 'UTC'); setZonePicker(false) })]),
    ...(tz !== browser && tz !== 'UTC' ? [choice(zoneName(tz), true, () => setZonePicker(true))] : []),
    choice('Other time zone…', false, () => setZonePicker(true)),
  ]
  return (
    <Menu
      label="Range and time zone"
      selection="single"
      items={items}
      triggerClassName="btn ins-range"
      triggerLabel={`Range: ${label}, days cut in the ${zonePlace(tz)} time zone`}
      footer={`${covers}, ${zonePlace(tz)} time`}
    >
      <CalendarIcon />
      <span className="ins-range-label">{label}</span>
      <ChevronIcon className="ins-range-chevron" />
    </Menu>
  )
}

/** The parts of the range that need more than a menu row: the first and last day of a Custom range, and the full list of
    time zones once "Other time zone…" is chosen (or a zone outside the short list is set). Nothing shows otherwise. */
export function RangeDetails({ view }: { view: InsightsView }) {
  const { range, set, fromDay, toDay, today, tz, browser, zonePicker } = view
  const zones = useMemo(() => zoneChoices(browser), [browser])
  const custom = range === 'custom'
  const zone = zonePicker || (tz !== browser && tz !== 'UTC')
  if (!custom && !zone) return null
  return (
    <div className="ins-range-details" role="group" aria-label="Range details">
      {custom && (
        <div className="ins-days">
          <TextInput type="date" aria-label="First day" value={fromDay} max={toDay} onChange={(e) => { if (parseDay(e.target.value)) set('from', e.target.value) }} />
          <span aria-hidden="true">–</span>
          <TextInput type="date" aria-label="Last day" value={toDay} min={fromDay} max={today} onChange={(e) => { if (parseDay(e.target.value)) set('to', e.target.value) }} />
        </div>
      )}
      {zone && (
        <Select
          name="Time zone"
          value={zonePlace(tz)}
          items={[
            choice(`This browser (${zoneName(browser)})`, tz === browser, () => set('tz', null)),
            ...(browser === 'UTC' ? [] : [choice('UTC', tz === 'UTC', () => set('tz', 'UTC'))]),
            ...(tz !== browser && tz !== 'UTC' && !zones.common.includes(tz) && !zones.other.includes(tz) ? [choice(zoneName(tz), true, () => undefined)] : []),
            { group: 'Common time zones' },
            ...zones.common.map((z) => choice(zoneName(z), z === tz, () => set('tz', z))),
            ...(zones.other.length > 0 ? [{ group: 'All time zones' }, ...zones.other.map((z) => choice(zoneName(z), z === tz, () => set('tz', z)))] : []),
          ]}
        />
      )}
    </div>
  )
}

/** The filters that slice the data: Library and User, then the page's own (`children`). On a wide page they sit in a
    row (at the end of the Insights tab line, or under the Playback header). On a phone (`sheet`) they are one Filters
    button with the number of filters set (`active` counts the page's own), which opens a bottom sheet. */
export function ScopeFilters({ view, sheet = false, active = 0, children }: { view: InsightsView; sheet?: boolean; active?: number; children?: ReactNode }) {
  const { set, libraryId, userId } = view
  const [open, setOpen] = useState(false)
  const libraries = useLibraries().data?.items ?? []
  const users = useUsers().data ?? []
  const library = libraries.find((l) => l.id === libraryId)
  const user = users.find((u) => u.id === userId)
  const userName = (u: (typeof users)[number]) => u.display_name || u.username
  const selects = (
    <>
      <Select
        name="Library"
        value={library?.name ?? (libraryId ? 'Unknown library' : 'All')}
        items={[
          choice('All libraries', !libraryId, () => set('library', null)),
          ...libraries.map((l) => choice(l.name, l.id === libraryId, () => set('library', l.id))),
        ]}
      />
      <Select
        name="User"
        value={user ? userName(user) : userId ? 'Unknown user' : 'Everyone'}
        items={[
          choice('Everyone', !userId, () => set('user', null)),
          ...users.map((u) => choice(userName(u), u.id === userId, () => set('user', u.id))),
        ]}
      />
      {children}
    </>
  )
  if (!sheet) return <div className="ins-scope" role="group" aria-label="Filters">{selects}</div>
  const count = (libraryId ? 1 : 0) + (userId ? 1 : 0) + active
  return (
    <>
      <button type="button" className="btn" aria-haspopup="dialog" onClick={() => setOpen(true)}>
        <FilterIcon />Filters{count > 0 && <span className="ins-filter-count" aria-label={`, ${count} set`}>{count}</span>}
      </button>
      {open && (
        <Drawer variant="bottom" title="Filters" onClose={() => setOpen(false)}>
          <div className="ins-scope-sheet" role="group" aria-label="Filters">{selects}</div>
        </Drawer>
      )}
    </>
  )
}
