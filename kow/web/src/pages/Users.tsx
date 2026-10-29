import { useMemo, useState } from 'react'
import { useMe, useRoles, useUpdateUser, useUsers, type UserPatch } from '../api/users'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { Menu, type MenuEntry } from '../components/Menu'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { Tip, Toolbar, ToolDivider, ToolGroup } from '../components/Toolbar'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { useNow } from '../hooks/useNow'
import { useToast } from '../hooks/useToast'
import { AddIcon, ErrorIcon, FilterIcon, GearIcon } from '../icons'
import { UserDrawer } from './UserDrawer'
import { USER_COLUMNS, UsersTable } from './UsersTable'
import {
  FILTER_LABEL,
  FILTER_ORDER,
  accessOf,
  leadLine,
  matchesFilter,
  refusalFor,
  type FilterId,
  type UserRow,
} from './usersModel'
import './pages.css'
import './Users.css'

/** One prefs key per table; the page owns the instance so the gear menu and the table agree. */
const TABLE_STORE = localStorageTablePrefs('kow.users.table')
const DEFAULT_HIDDEN = USER_COLUMNS.filter((column) => column.defaultHidden).map((column) => column.id)

/** What the drawer is open for: a new person, or one person, optionally landing in the password field. */
type Open = { id?: string; focus?: 'password' } | null

/** The two changes that ask first: switching someone off, and taking admin from yourself. */
type Ask = { kind: 'disable' | 'demote'; id: string } | null

export function Users() {
  const toast = useToast()
  const { query } = useGlobalSearch()
  const now = useNow()
  const me = useMe()
  const usersQ = useUsers()
  const rolesQ = useRoles()
  const update = useUpdateUser()
  const tablePrefs = useTablePrefs(TABLE_STORE, DEFAULT_HIDDEN)
  const [filter, setFilter] = useState<FilterId>('all')
  const [open, setOpen] = useState<Open>(null)
  const [ask, setAsk] = useState<Ask>(null)

  const users = useMemo(() => usersQ.data ?? [], [usersQ.data])
  const roles = useMemo(() => rolesQ.data ?? [], [rolesQ.data])
  const rows: UserRow[] = users.map((user) => ({ user, access: accessOf(user, roles) }))
  const q = query.trim().toLowerCase()
  const searched = rows.filter((r) => !q || `${r.user.display_name} ${r.user.username}`.toLowerCase().includes(q))
  const shown = searched.filter((r) => matchesFilter(r, filter))

  // Access depends on the roles, so a table drawn before they arrive would call everyone "No access".
  const loading = usersQ.isPending || rolesQ.isPending
  const failed = (usersQ.isError && !usersQ.data) || (rolesQ.isError && !rolesQ.data)
  const retry = () => { void usersQ.refetch(); void rolesQ.refetch() }

  const userOf = (id: string) => users.find((u) => u.id === id)
  const editing = open?.id ? userOf(open.id) : undefined

  const change = (id: string, patch: UserPatch, done: string, after?: () => void) =>
    update.mutate({ id, patch }, {
      onSuccess: () => { toast(done); after?.() },
      onError: (error) => { after?.(); toast(refusalFor(error).text) },
    })

  const setAdmin = (id: string, admin: boolean) => {
    const user = userOf(id)
    if (!user) return
    if (!admin && id === me.id) return setAsk({ kind: 'demote', id })
    change(id, { is_admin: admin }, admin ? `${user.display_name} is an admin.` : `${user.display_name} is no longer an admin.`)
  }

  const enable = (id: string) => {
    const user = userOf(id)
    if (user) change(id, { disabled: false }, `Enabled ${user.display_name}.`)
  }

  const confirmAsk = () => {
    const user = ask ? userOf(ask.id) : undefined
    if (!ask || !user) return setAsk(null)
    if (ask.kind === 'disable') change(ask.id, { disabled: true }, `Disabled ${user.display_name}.`, () => setAsk(null))
    else change(ask.id, { is_admin: false }, 'You are no longer an admin.', () => setAsk(null))
  }

  const filterCount = (id: FilterId) => searched.filter((r) => matchesFilter(r, id)).length
  const filterItems: MenuEntry[] = FILTER_ORDER.map((id) => ({
    label: `${FILTER_LABEL[id]} (${filterCount(id)})`,
    onSelect: () => setFilter(id),
    checked: filter === id,
  }))
  const filterLabel = filter === 'all' ? 'Filter users' : `Filter: ${FILTER_LABEL[filter]}`
  const lead = loading || failed ? '' : filter === 'all' ? leadLine(shown) : `${shown.length} of ${searched.length} · ${FILTER_LABEL[filter]}`

  const columnChoices = USER_COLUMNS.filter((column) => column.hideable !== false)
  const hiddenColumns = columnChoices.filter((column) => tablePrefs.isHidden(column.id)).length
  const columnItems: MenuEntry[] = [
    { group: 'Columns' },
    ...columnChoices.map((column) => ({
      label: column.header,
      checked: !tablePrefs.isHidden(column.id),
      onSelect: () => tablePrefs.toggle(column.id),
    })),
    'separator',
    { label: 'Show all columns', onSelect: tablePrefs.showAll },
  ]
  const customised = columnChoices.some((column) => tablePrefs.isHidden(column.id) !== DEFAULT_HIDDEN.includes(column.id))
  const settingsLabel = !customised
    ? 'Table settings'
    : `Table settings: ${hiddenColumns} of ${columnChoices.length} columns hidden`

  const asked = ask ? userOf(ask.id) : undefined
  const table = (items: UserRow[], skeleton = false) => (
    <UsersTable
      rows={items}
      now={now}
      meId={me.id}
      prefs={tablePrefs}
      loading={skeleton}
      onEdit={(id) => setOpen({ id })}
      onResetPassword={(id) => setOpen({ id, focus: 'password' })}
      onDisable={(id) => setAsk({ kind: 'disable', id })}
      onEnable={enable}
      onSetAdmin={setAdmin}
    />
  )

  return (
    <div className="list-page page-head users-page">
      <div className="title-row">
        <h1>Users</h1>
      </div>

      <Toolbar label="User actions" lead={<span className="count">{lead}</span>}>
        <ToolGroup>
          <button type="button" className="icon-btn add-btn" aria-label="Add user" onClick={() => setOpen({})}>
            <AddIcon />
            <Tip>Add user</Tip>
          </button>
        </ToolGroup>
        <ToolDivider />
        <ToolGroup>
          <Menu
            label="Filter users"
            triggerClassName={`icon-btn filter-btn${filter === 'all' ? '' : ' on'}`}
            triggerLabel={filterLabel}
            triggerTip={filterLabel}
            selection="single"
            items={filterItems}
          >
            <FilterIcon />
          </Menu>
          <Menu
            label="Table settings"
            triggerClassName={`icon-btn table-settings-btn${customised ? ' on' : ''}`}
            triggerLabel={settingsLabel}
            triggerTip={settingsLabel}
            triggerTipEnd
            selection="multiple"
            items={columnItems}
            closeOnSelect={false}
          >
            <GearIcon />
          </Menu>
        </ToolGroup>
      </Toolbar>

      {loading ? (
        table([], true)
      ) : failed ? (
        <section aria-label="Users">
          <div className="err" role="alert">
            <ErrorIcon />
            <span>Couldn't load users. Is the server running?</span>
            <button className="btn text" type="button" onClick={retry}>Retry</button>
          </div>
        </section>
      ) : rows.length === 0 ? (
        <section aria-label="Users">
          <div className="empty">
            <span>No users yet. Add one so someone besides you can sign in.</span>
            <button className="btn" type="button" onClick={() => setOpen({})}>Add a user</button>
          </div>
        </section>
      ) : shown.length === 0 ? (
        <p className="live-none" role="status">No user matches this view.</p>
      ) : (
        table(shown)
      )}

      {open && (open.id === undefined || editing) && (
        <UserDrawer
          key={open.id ?? 'new'}
          user={editing}
          roles={roles}
          focus={open.focus}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
        />
      )}

      {ask && asked && (
        <ConfirmDialog
          layer="page"
          tone="danger"
          title={ask.kind === 'disable' ? `Disable ${asked.display_name}?` : 'Remove your own admin role?'}
          confirmLabel={ask.kind === 'disable' ? 'Disable' : 'Remove admin'}
          pendingLabel={ask.kind === 'disable' ? 'Disabling…' : 'Removing…'}
          pending={update.isPending}
          onConfirm={confirmAsk}
          onCancel={() => setAsk(null)}
        >
          <p>
            {ask.kind === 'demote'
              ? "You stop seeing this page and can't manage users until another admin gives the role back."
              : asked.id === me.id
                ? "This is you. You're signed out here and can't sign in again until another admin enables you."
                : `${asked.display_name} is signed out everywhere and can't sign in until you enable them.`}
          </p>
        </ConfirmDialog>
      )}
    </div>
  )
}
