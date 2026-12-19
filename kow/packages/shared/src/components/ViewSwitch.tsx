import type { ReactNode } from 'react'
import { Segmented } from './Fields'
import { TableIcon, ViewCardsIcon, ViewListIcon } from '../icons'

export type ViewKind = 'list' | 'cards' | 'table'

const LABELS: Record<ViewKind, string> = { list: 'List', cards: 'Cards', table: 'Table' }
const ICONS: Record<ViewKind, ReactNode> = { list: <ViewListIcon />, cards: <ViewCardsIcon />, table: <TableIcon /> }

/** The switch between the ways to show the same items: a `Segmented` capsule of icons. The search page, the episodes of
    a series and the release rules use it; each keeps its own choice. */
export function ViewSwitch<V extends ViewKind>({ label, views, value, onChange }: { label: string; views: readonly V[]; value: V; onChange: (view: V) => void }) {
  return <Segmented label={label} options={[...views]} labels={LABELS} icons={ICONS} value={value} onChange={(v) => onChange(v as V)} />
}
