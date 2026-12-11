/* The apps table: one row per OpenID Connect client. */
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { CopyButton } from '../components/CopyButton'
import { Menu, type MenuEntry, DotsIcon } from '@kow/shared'
import type { TablePrefsController } from '../components/tablePrefs'
import type { OIDCClient, Role } from '../api/queries/oidc'
import { DEFAULT_SORT, accessNames, day, sortValue, type SortKey } from './appsModel'

export type AppColumnId = SortKey | 'client_id' | 'act'
type AppColumn = DataTableColumn<OIDCClient, AppColumnId>
type AppColumnInfo = Omit<AppColumn, 'render' | 'sortValue'>

export const APP_COLUMNS: readonly AppColumnInfo[] = [
  { id: 'name', header: 'Name', hideable: false, label: false, cellClassName: 'name', minWidth: 160 },
  { id: 'client_id', header: 'Client ID', defaultWidth: 300, cellClassName: 'cid' },
  { id: 'type', header: 'Type', defaultWidth: 120, cellClassName: 'kind' },
  { id: 'access', header: 'Allowed roles', defaultWidth: 220, cellClassName: 'access' },
  { id: 'created', header: 'Created', numeric: true, defaultWidth: 124, cellClassName: 'created dim' },
  {
    id: 'act',
    header: 'Actions',
    defaultWidth: 44,
    hideable: false,
    resizable: false,
    headerHidden: true,
    label: false,
    cellClassName: 'act',
    pinned: 'right',
  },
]

export interface AppTableActions {
  onEdit: (id: string) => void
  onDelete: (id: string) => void
}

/** Up to two role names, then how many more. */
const ROLE_SHOWN = 2

function Access({ names }: { names: string[] }) {
  if (names.length === 0) return <span className="pill">Everyone</span>
  const rest = names.length - ROLE_SHOWN
  return (
    <span className="app-pills" title={names.join(', ')}>
      {names.slice(0, ROLE_SHOWN).map((name) => <span key={name} className="pill">{name}</span>)}
      {rest > 0 && <span className="pill">+{rest}</span>}
    </span>
  )
}

const cells = (roles: Role[], actions: AppTableActions): Record<AppColumnId, Pick<AppColumn, 'render' | 'sortValue'>> => ({
  name: { sortValue: (c) => sortValue(c, 'name'), render: (c) => <span className="nm">{c.name}</span> },
  client_id: {
    render: (c) => (
      <span className="cid-row">
        <code className="mono">{c.id}</code>
        <CopyButton icon value={c.id} label={`Copy client ID of ${c.name}`} />
      </span>
    ),
  },
  type: { sortValue: (c) => sortValue(c, 'type'), render: (c) => <span className="pill">{c.is_public ? 'Public' : 'Confidential'}</span> },
  access: { sortValue: (c) => sortValue(c, 'access'), render: (c) => <Access names={accessNames(c, roles)} /> },
  created: { sortValue: (c) => sortValue(c, 'created'), render: (c) => day(c.created_at) },
  act: {
    render: (c) => {
      const items: MenuEntry[] = [
        { label: 'Edit', onSelect: () => actions.onEdit(c.id) },
        'separator',
        { label: 'Delete', onSelect: () => actions.onDelete(c.id) },
      ]
      return (
        <Menu label={`Actions for ${c.name}`} triggerClassName="icon-btn row-menu" triggerLabel={`Actions for ${c.name}`} items={items}>
          <DotsIcon />
        </Menu>
      )
    },
  },
})

interface AppsTableProps extends AppTableActions {
  rows: OIDCClient[]
  roles: Role[]
  prefs: TablePrefsController
  loading?: boolean
}

export function AppsTable({ rows, roles, prefs, loading = false, ...actions }: AppsTableProps) {
  const byId = cells(roles, actions)
  return (
    <DataTable
      className="apps-table dt-flat"
      label="Apps"
      rows={rows}
      columns={APP_COLUMNS.map((info) => ({ ...info, ...byId[info.id] }))}
      rowKey={(c) => c.id}
      initialSort={{ id: DEFAULT_SORT.key, dir: DEFAULT_SORT.dir }}
      prefs={prefs}
      onRowOpen={actions.onEdit}
      plainClickOpens
      loading={loading}
    />
  )
}
