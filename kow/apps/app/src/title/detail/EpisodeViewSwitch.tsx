import { Segmented, TableIcon, ViewListIcon } from '@kow/shared'

export type EpisodeView = 'list' | 'table'

const VIEWS = ['list', 'table']
const LABELS = { list: 'List', table: 'Table' }
const ICONS = { list: <ViewListIcon />, table: <TableIcon /> }

/** The switch between the two ways to list episodes: with pictures and descriptions, or as a compact table. It is the
    shared `Segmented` capsule, as on the search page. */
export function EpisodeViewSwitch({ view, onChange }: { view: EpisodeView; onChange: (view: EpisodeView) => void }) {
  return <Segmented label="Episode view" options={VIEWS} labels={LABELS} icons={ICONS} value={view} onChange={(v) => onChange(v as EpisodeView)} />
}
