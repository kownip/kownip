import { useMemo, type ReactNode } from 'react'
import { Select, Surface, TextInput, type MenuEntry } from '@kow/shared'
import { useLibraries } from '../../api/queries/libraries'
import { useUsers } from '../../api/queries/users'
import { PresetGroup } from '../../components/PresetGroup'
import { RANGES, RANGE_LABEL, parseDay, zoneChoices, zoneName } from './insightsModel'
import type { InsightsView } from './useInsightsView'

/** One choice of a filter menu, ticked when it is the current one. */
export const choice = (label: string, checked: boolean, onSelect: () => void): MenuEntry => ({ label, checked, onSelect })

/** The filters under the Insights tabs and above the History table: the range presets (and the days of a Custom
    range) at the left, then the Library, User and Time zone menus. `children` are the page's own menus, put before the
    time zone. */
export function InsightsFilterBar({ view, children }: { view: InsightsView; children?: ReactNode }) {
  const { range, set, chooseRange, fromDay, toDay, today, libraryId, userId, tz, browser } = view
  const libraries = useLibraries().data?.items ?? []
  const users = useUsers().data ?? []
  const zones = useMemo(() => zoneChoices(browser), [browser])
  const library = libraries.find((l) => l.id === libraryId)
  const user = users.find((u) => u.id === userId)
  const userName = (u: (typeof users)[number]) => u.display_name || u.username
  // The button names only the place ("New York"), so the filter row fits on one line; the menu has the full names.
  const zoneValue = zoneName(tz).split('/').pop() ?? tz
  return (
    <Surface variant="panel" className="ins-filters" role="group" aria-label="Filters">
      <PresetGroup label="Range" options={RANGES} labels={RANGE_LABEL} value={range} onChange={chooseRange} />
      {range === 'custom' && (
        <div className="ins-days">
          <TextInput type="date" aria-label="First day" value={fromDay} max={toDay} onChange={(e) => { if (parseDay(e.target.value)) set('from', e.target.value) }} />
          <span aria-hidden="true">–</span>
          <TextInput type="date" aria-label="Last day" value={toDay} min={fromDay} max={today} onChange={(e) => { if (parseDay(e.target.value)) set('to', e.target.value) }} />
        </div>
      )}
      <div className="ins-selects">
        <Select
          name="Library"
          value={library?.name ?? (libraryId ? 'Unknown library' : 'All libraries')}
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
        <Select
          name="Time zone"
          value={zoneValue}
          items={[
            choice(`This browser (${zoneName(browser)})`, tz === browser, () => set('tz', null)),
            ...(browser === 'UTC' ? [] : [choice('UTC', tz === 'UTC', () => set('tz', 'UTC'))]),
            ...(tz !== browser && tz !== 'UTC' && !zones.common.includes(tz) && !zones.other.includes(tz) ? [choice(zoneName(tz), true, () => undefined)] : []),
            { group: 'Common time zones' },
            ...zones.common.map((z) => choice(zoneName(z), z === tz, () => set('tz', z))),
            ...(zones.other.length > 0 ? [{ group: 'All time zones' }, ...zones.other.map((z) => choice(zoneName(z), z === tz, () => set('tz', z)))] : []),
          ]}
        />
      </div>
    </Surface>
  )
}
