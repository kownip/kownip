import { useMemo, useState } from 'react'
import {
  ConfirmDialog, ErrorPanel, Menu, Panel, useToast, AddIcon, GearIcon, KeyIcon, RefreshIcon, type MenuEntry, EmptyState, PageHeader
} from '@kow/shared'
import { isProviderOff, useDeleteClient, useOidcClients, useOidcRoles, useProviderOn, useRotateKey, type OIDCClient } from '../api/queries/oidc'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { ADMIN_TABLES } from '../storageKeys'
import { APPS_PATH } from '../components/navItems'
import { pageLead } from '../components/PageLead'
import { SectionNav } from '../components/SectionNav'
import { Link } from '../router'
import { Tip, Toolbar, ToolDivider, ToolGroup } from '../components/Toolbar'
import { AppDrawer } from './AppDrawer'
import { AppSecret } from './AppSecret'
import { APP_COLUMNS, AppsTable } from './AppsTable'
import { refusalFor } from './appsModel'
import './pages.css'
import './Apps.css'

const TABLE_STORE = localStorageTablePrefs(ADMIN_TABLES.apps)
const DEFAULT_HIDDEN = APP_COLUMNS.filter((column) => column.defaultHidden).map((column) => column.id)

/** What the drawer is open for: a new app, or one app. */
type Open = { id?: string } | null

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** Shown instead of the table when the server cannot sign people in to other apps. */
function ProviderOff() {
  return (
    <Panel title="Signing in to other apps is off" className="apps-off">
      <p>kownip can sign people in to other apps only when the public URL of this server uses https, or is localhost.</p>
      <p>
        Set the public URL in <Link to="/settings?area=signin">Settings → Sign-in</Link>. The change applies at once, and
        this page then lists your apps.
      </p>
    </Panel>
  )
}

export function Apps() {
  const toast = useToast()
  const provider = useProviderOn()
  const clientsQ = useOidcClients(provider.on)
  const rolesQ = useOidcRoles()
  const rotate = useRotateKey()
  const del = useDeleteClient()
  const tablePrefs = useTablePrefs(TABLE_STORE, DEFAULT_HIDDEN)
  const [open, setOpen] = useState<Open>(null)
  const [rotating, setRotating] = useState(false)
  const [rotateError, setRotateError] = useState<string>()
  const [deleting, setDeleting] = useState<string | null>(null)
  const [shown, setShown] = useState<{ client: OIDCClient; secret: string } | null>(null)

  const clients = useMemo(() => clientsQ.data ?? [], [clientsQ.data])
  const roles = useMemo(() => rolesQ.data ?? [], [rolesQ.data])
  const off = provider.known && (!provider.on || isProviderOff(clientsQ.error))
  const rows = clients
  const loading = !off && (!provider.known || clientsQ.isPending || rolesQ.isPending)
  const failed = !off && !loading && clientsQ.isError
  const editing = open?.id ? clients.find((c) => c.id === open.id) : undefined
  const lead = off || loading || failed ? '' : `${plural(rows.length, 'app')} · ${rows.filter((c) => c.is_public).length} public`

  const retry = () => { void clientsQ.refetch(); void rolesQ.refetch() }

  const columnChoices = APP_COLUMNS.filter((column) => column.hideable !== false)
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
  const hidden = columnChoices.filter((column) => tablePrefs.isHidden(column.id)).length
  const customised = columnChoices.some((column) => tablePrefs.isHidden(column.id) !== DEFAULT_HIDDEN.includes(column.id))
  const settingsLabel = !customised ? 'Table settings' : `Table settings: ${hidden} of ${columnChoices.length} columns hidden`

  const doRotate = () => {
    setRotateError(undefined)
    rotate.mutate(undefined, {
      onSuccess: () => { setRotating(false); toast('Signing key rotated.') },
      onError: (error) => setRotateError(refusalFor(error).text),
    })
  }

  const target = deleting ? clients.find((c) => c.id === deleting) : undefined
  const doDelete = () => {
    if (!target) return setDeleting(null)
    del.mutate(target.id, {
      onSuccess: () => { toast(`Deleted ${target.name}.`); setDeleting(null) },
      onError: (error) => { setDeleting(null); toast(refusalFor(error).text) },
    })
  }

  return (
    <div className="list-page page-head apps-page">
      <PageHeader title="Apps" {...pageLead('apps')} />
      <SectionNav page={APPS_PATH} />

      <Toolbar label="App actions" lead={<span className="count">{lead}</span>}>
        <ToolGroup>
          <button type="button" className="icon-btn add-btn" aria-label="Add app" disabled={off} onClick={() => setOpen({})}>
            <AddIcon />
            <Tip>Add app</Tip>
          </button>
        </ToolGroup>
        <ToolDivider />
        <ToolGroup>
          <button type="button" className="icon-btn" aria-label="Refresh apps" disabled={off} onClick={retry}>
            <RefreshIcon />
            <Tip>Refresh apps</Tip>
          </button>
          <button type="button" className="icon-btn" aria-label="Rotate signing key" disabled={off} onClick={() => { setRotateError(undefined); setRotating(true) }}>
            <KeyIcon />
            <Tip>Rotate signing key</Tip>
          </button>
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

      {off ? (
        <ProviderOff />
      ) : loading ? (
        <AppsTable rows={[]} roles={roles} prefs={tablePrefs} loading onEdit={() => {}} onDelete={() => {}} />
      ) : failed ? (
        <section aria-label="Apps">
          <ErrorPanel error={clientsQ.error} title="Couldn't load the apps" onRetry={retry} />
        </section>
      ) : clients.length === 0 ? (
        <section aria-label="Apps">
          <EmptyState className="empty" action={<button className="btn" type="button" onClick={() => setOpen({})}>Add an app</button>}>No apps yet. Add one so people can sign in to it with their kownip account.</EmptyState>
        </section>
      ) : rows.length === 0 ? (
        <EmptyState className="live-none" role="status">No app matches this search.</EmptyState>
      ) : (
        <AppsTable rows={rows} roles={roles} prefs={tablePrefs} onEdit={(id) => setOpen({ id })} onDelete={setDeleting} />
      )}

      {open && (open.id === undefined || editing) && (
        <AppDrawer
          key={open.id ?? 'new'}
          client={editing}
          roles={roles}
          onClose={() => setOpen(null)}
          onSaved={(client, secret, created) => {
            setOpen(null)
            if (secret) setShown({ client, secret })
            else toast(created ? `Added ${client.name}.` : `Saved ${client.name}.`)
          }}
          onDeleted={(client) => { setOpen(null); toast(`Deleted ${client.name}.`) }}
        />
      )}

      {shown && <AppSecret layer="page" clientId={shown.client.id} secret={shown.secret} onClose={() => setShown(null)} />}

      {rotating && (
        <ConfirmDialog
          layer="page"
          title="Rotate the signing key?"
          confirmLabel="Rotate key"
          pendingLabel="Rotating…"
          pending={rotate.isPending}
          onConfirm={doRotate}
          onCancel={() => setRotating(false)}
        >
          <p>kownip makes a new key to sign tokens. Your apps keep working. The old key stays published for 25 hours, so tokens signed with it stay valid until they expire.</p>
          {rotateError && <p className="form-error" role="alert">{rotateError}</p>}
        </ConfirmDialog>
      )}

      {target && (
        <ConfirmDialog
          layer="page"
          tone="danger"
          title={`Delete ${target.name}?`}
          confirmLabel="Delete"
          pendingLabel="Deleting…"
          pending={del.isPending}
          onConfirm={doDelete}
          onCancel={() => setDeleting(null)}
        >
          <p>This signs everyone out of {target.name} and removes its secrets. The app can no longer sign people in.</p>
        </ConfirmDialog>
      )}
    </div>
  )
}
