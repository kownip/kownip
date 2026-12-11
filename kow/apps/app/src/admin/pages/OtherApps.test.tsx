import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { cancelConfirm, confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

interface Key { id: string; name: string; user_id: string; username: string; created_at: string; last_used_at: string | null; revoked_at: string | null }
interface Setting { key: string; type: string; value?: string | number; minimum?: number; default?: string | number; source: string; writable: boolean; restart_required: boolean; description: string; options?: string[] }

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const refuse = (status: number, code: string, details?: unknown, message = code) => json(status, { error: { code, message, details } })

const key = (id: string, name: string, extra: Partial<Key> = {}): Key => ({
  id, name, user_id: 'u-linus', username: 'linus', created_at: '2026-11-20T10:00:00Z', last_used_at: null, revoked_at: null, ...extra,
})
const setting = (k: string, value?: string, extra: Partial<Setting> = {}): Setting => ({
  key: k, type: 'string', value, source: value === undefined ? 'default' : 'stored', writable: true, restart_required: false, description: '', ...extra,
})

let calls: { key: string; body: unknown }[]
let keys: Key[]
let settings: Setting[]
let createAnswer: (() => Response) | undefined
let patchAnswer: ((body: Record<string, unknown>) => Response | undefined) | undefined
let rebuildAnswer: () => Response
let strmStatus: unknown
let nfsListener: unknown
let mountStatus: unknown
let acquisition: boolean

beforeEach(() => {
  localStorage.clear()
  calls = []
  acquisition = true
  createAnswer = undefined
  patchAnswer = undefined
  rebuildAnswer = () => json(202, { id: 'j1', kind: 'export_strm', promoted: false })
  strmStatus = { state: 'ok', message: 'Wrote 12 files.', files_written: 12, files_removed: 3, errors: 0 }
  nfsListener = { listening: false, port: 11111, error: null }
  mountStatus = { state: 'off', path: null, since: new Date(Date.now() - 60 * 60_000).toISOString(), error: null, note: null, last_error: null, last_error_at: null }
  keys = [
    key('k-jelly', 'Jellyfin', { last_used_at: new Date(Date.now() - 5 * 60_000).toISOString() }),
    key('k-old', 'Old Plex', { revoked_at: '2026-11-25T10:00:00Z' }),
  ]
  settings = [
    setting('KOWNIP_SERVER_PUBLIC_URL', 'https://media.example.com'),
    setting('KOWNIP_EXPORT_STRM_ENABLED', 'false', { type: 'enum', options: ['true', 'false'] }),
    setting('KOWNIP_EXPORT_STRM_DIR'),
    setting('KOWNIP_EXPORT_STRM_KEY'),
    setting('KOWNIP_EXPORT_STRM_BASE_URL'),
    setting('KOWNIP_EXPORT_STRM_FILES', 'on_demand', { type: 'enum', options: ['on_demand', 'all'] }),
    setting('KOWNIP_EXPORT_WEBDAV_ENABLED', 'false', { type: 'enum', options: ['true', 'false'] }),
    setting('KOWNIP_EXPORT_NFS_ENABLED', 'false', { type: 'enum', options: ['true', 'false'] }),
    setting('KOWNIP_EXPORT_NFS_PORT', undefined, { type: 'integer', minimum: 1, default: 11111 }),
    setting('KOWNIP_EXPORT_MOUNT_KEY'),
    setting('KOWNIP_EXPORT_MOUNT_PATH'),
  ]
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ key: `${method} ${path}`, body })
    if (path === '/api/v1/auth/me') return json(200, { id: 'u-ada', username: 'ada', display_name: 'Ada', is_admin: true, disabled: false, created_at: '', updated_at: '' })
    if (path === '/api/v1/server') return json(200, { name: '', version: 'dev', spec_version: '1', signin: { methods: ['password'], artwork: 'forest' }, oidc_provider: true, acquisition })
    if (path === '/api/v1/admin/users') {
      return json(200, { items: [
        { id: 'u-linus', username: 'linus', display_name: 'Linus', is_admin: false, disabled: false, created_at: '', updated_at: '' },
        { id: 'u-ada', username: 'ada', display_name: 'Ada', is_admin: true, disabled: false, created_at: '', updated_at: '' },
      ], next_cursor: null })
    }
    if (path === '/api/v1/admin/access-keys' && method === 'GET') return json(200, { items: keys })
    if (path === '/api/v1/admin/access-keys' && method === 'POST') {
      if (createAnswer) return createAnswer()
      const made = key('k-new', body.name, { user_id: body.user_id, username: body.user_id === 'u-ada' ? 'ada' : 'linus' })
      keys = [...keys, made]
      return json(201, { ...made, secret: 'ksk_secret-shown-once' })
    }
    const one = path.match(/^\/api\/v1\/admin\/access-keys\/([^/]+)$/)
    if (one && method === 'DELETE') {
      keys = keys.map((k) => (k.id === one[1] ? { ...k, revoked_at: '2026-12-01T09:00:00Z' } : k))
      return json(204)
    }
    if (path === '/api/v1/admin/config' && method === 'GET') return json(200, { items: settings })
    if (path === '/api/v1/admin/config' && method === 'PATCH') {
      const refused = patchAnswer?.(body)
      if (refused) return refused
      settings = settings.map((s) => (s.key in body ? { ...s, value: body[s.key] ?? undefined, source: body[s.key] === null ? 'default' : 'stored' } : s))
      return json(200, { items: settings })
    }
    if (path === '/api/v1/admin/schedules') {
      const manual = { scope: 'server', schedule: 'manual', cadence_s: null, last_run: null, next_run: null, runs_as_task: false }
      return json(200, { items: [
        { id: 'export.strm', label: '.strm export', scope: 'server', schedule: '1h0m0s', cadence_s: 3600, last_run: new Date(Date.now() - 2 * 60_000).toISOString(), next_run: null, runs_as_task: false, status: strmStatus },
        { id: 'export.nfs', label: 'NFS export', ...manual, listener: nfsListener },
        { id: 'export.mount', label: 'Library mount', ...manual, mount: mountStatus },
      ] })
    }
    if (path === '/api/v1/admin/exports/strm/rebuild' && method === 'POST') return rebuildAnswer()
    return json(404, {})
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function renderAt(route: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(route)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const sent = (k: string) => calls.filter((c) => c.key === k)
const table = () => screen.getByRole('table', { name: 'Access keys' })
const rowOf = (name: string) => within(table()).getByText(name).closest('tr')!
const rowNamed = (name: string) => screen.getByText(name, { selector: '.kow-set-name' }).closest('li')!

/* Access keys */

test('lists the keys: user, last used, and a revoked key greyed with no actions', async () => {
  renderAt('/apps/keys')
  await within(await screen.findByRole('table', { name: 'Access keys' })).findByText('Jellyfin')
  expect(screen.getByText('2 keys · 1 revoked')).toBeTruthy()
  expect(within(rowOf('Jellyfin')).getByText('linus')).toBeTruthy()
  expect(within(rowOf('Jellyfin')).getByText('5 min ago')).toBeTruthy()
  expect(within(rowOf('Old Plex')).getByText('never')).toBeTruthy()
  expect(within(rowOf('Old Plex')).getByText('Revoked 2026-11-25')).toBeTruthy()
  expect(rowOf('Old Plex').className).toContain('is-revoked')
  expect(within(rowOf('Old Plex')).queryByRole('button', { name: /^Actions for/ })).toBeNull()
  expect(within(rowOf('Jellyfin')).getByRole('button', { name: 'Actions for Jellyfin' })).toBeTruthy()
})

async function openCreate() {
  renderAt('/apps/keys')
  await screen.findByText('Jellyfin')
  fireEvent.click(screen.getByRole('button', { name: 'New access key' }))
  return screen.findByRole('form', { name: 'New access key' })
}

test('makes a key, shows its secret once with a copy button, and forgets it on close', async () => {
  const writeText = vi.fn(async () => {})
  vi.stubGlobal('navigator', { clipboard: { writeText } })
  vi.stubGlobal('isSecureContext', true)
  const form = await openCreate()
  await waitFor(() => expect(within(form).getByRole('option', { name: 'Ada (ada)' })).toBeTruthy())
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: '  Infuse  ' } })
  fireEvent.change(within(form).getByLabelText('User'), { target: { value: 'u-ada' } })
  fireEvent.click(screen.getByRole('button', { name: 'Make key' }))
  await waitFor(() => expect(sent('POST /api/v1/admin/access-keys')).toHaveLength(1))
  expect(sent('POST /api/v1/admin/access-keys')[0]!.body).toEqual({ name: 'Infuse', user_id: 'u-ada' })

  const dialog = await screen.findByRole('alertdialog')
  expect(dialog.textContent).toContain("Copy it now; it won't be shown again.")
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('ksk_secret-shown-once')
  fireEvent.click(within(dialog).getByRole('button', { name: 'Copy secret' }))
  await waitFor(() => expect(writeText).toHaveBeenCalledWith('ksk_secret-shown-once'))
  fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(screen.queryByText('ksk_secret-shown-once')).toBeNull()
  expect(await within(table()).findByText('Infuse')).toBeTruthy()
})

test('asks for a name and a user before it sends anything', async () => {
  await openCreate()
  fireEvent.click(screen.getByRole('button', { name: 'Make key' }))
  expect(await screen.findByText('Give the key a name.')).toBeTruthy()
  expect(screen.getByText('Choose a user.')).toBeTruthy()
  expect(sent('POST /api/v1/admin/access-keys')).toHaveLength(0)
})

test('shows invalid_name on the name field', async () => {
  createAnswer = () => refuse(400, 'invalid_name', undefined, 'name must be 1 to 200 characters')
  const form = await openCreate()
  await waitFor(() => expect(within(form).getByRole('option', { name: 'Linus (linus)' })).toBeTruthy())
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'x' } })
  fireEvent.change(within(form).getByLabelText('User'), { target: { value: 'u-linus' } })
  fireEvent.click(screen.getByRole('button', { name: 'Make key' }))
  expect(await screen.findByText('Use a name of 1 to 200 characters.')).toBeTruthy()
  expect(within(form).getByLabelText('Name').getAttribute('aria-invalid')).toBe('true')
  expect(screen.queryByRole('alertdialog')).toBeNull()
})

test('revokes a key after a confirm; the key stays listed, greyed', async () => {
  renderAt('/apps/keys')
  await screen.findByText('Jellyfin')
  fireEvent.click(within(rowOf('Jellyfin')).getByRole('button', { name: 'Actions for Jellyfin' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Revoke' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog.textContent).toContain('can no longer read the library')
  expect(sent('DELETE /api/v1/admin/access-keys/k-jelly')).toHaveLength(0)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Revoke' }))
  await waitFor(() => expect(sent('DELETE /api/v1/admin/access-keys/k-jelly')).toHaveLength(1))
  await waitFor(() => expect(rowOf('Jellyfin').className).toContain('is-revoked'))
  expect(within(rowOf('Jellyfin')).queryByRole('button', { name: /^Actions for/ })).toBeNull()
})

/* .strm export */

test('shows the export settings, the last run, and Rebuild now off while the export is off', async () => {
  renderAt('/apps/strm')
  expect(await screen.findByText('Wrote 12 files.')).toBeTruthy()
  expect(screen.getByText('12')).toBeTruthy()
  expect(screen.getByText('3')).toBeTruthy()
  expect(within(rowNamed('Folder')).getByText('Required')).toBeTruthy()
  expect(within(rowNamed('Access key')).getByText('Required')).toBeTruthy()
  expect(within(rowNamed('Base URL')).queryByText('Required')).toBeNull()
  expect(within(rowNamed('Base URL')).getByRole('textbox').getAttribute('placeholder')).toBe('https://media.example.com')
  expect((screen.getByRole('radio', { name: 'Only on-demand' }) as HTMLInputElement).checked).toBe(true)
  expect(screen.getByText(/can't read them any other way/)).toBeTruthy()
  expect(screen.getByText(/to probe it and make\s+thumbnails/)).toBeTruthy()
  expect((screen.getByRole('button', { name: 'Rebuild now' }) as HTMLButtonElement).disabled).toBe(true)
  expect(within(rowNamed('Access key')).getByRole('link', { name: 'Make an access key' }).getAttribute('href')).toContain('/apps/keys')
})

test('without acquisition there is no choice of files: the export holds all of them', async () => {
  acquisition = false
  renderAt('/apps/strm')
  expect(await screen.findByText('Wrote 12 files.')).toBeTruthy()
  expect(screen.queryByRole('radiogroup', { name: 'Files' })).toBeNull()
  expect(screen.queryByRole('radio', { name: 'Only on-demand' })).toBeNull()
  expect(document.body.textContent).not.toMatch(/Usenet|torrent|provider/)
})

test('saves the folder on Enter and stamps the row', async () => {
  renderAt('/apps/strm')
  const input = within(await screen.findByText('Folder', { selector: '.kow-set-name' }).then((n) => n.closest('li')!)).getByRole('textbox')
  fireEvent.change(input, { target: { value: '/srv/strm' } })
  fireEvent.keyDown(input, { key: 'Enter' })
  fireEvent.blur(input)
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_EXPORT_STRM_DIR: '/srv/strm' })
  expect(await within(rowNamed('Folder')).findByText('Saved')).toBeTruthy()
  await waitFor(() => expect(within(rowNamed('Folder')).queryByText('Required')).toBeNull())
})

test('the key picker lists keys that are not revoked, and saves the one chosen', async () => {
  renderAt('/apps/strm')
  await screen.findByText('Wrote 12 files.')
  fireEvent.click(await screen.findByRole('button', { name: 'Access key: Choose a key' }))
  expect(screen.queryByRole('menuitemradio', { name: /Old Plex/ })).toBeNull()
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Jellyfin (linus)' }))
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_EXPORT_STRM_KEY: 'k-jelly' })
})

test('turning the export on without a folder shows moss\'s refusal on the folder, in plain words', async () => {
  patchAnswer = (body) => ('KOWNIP_EXPORT_STRM_ENABLED' in body
    ? refuse(400, 'invalid_value', { key: 'KOWNIP_EXPORT_STRM_DIR', reason: 'the export needs a folder' })
    : undefined)
  renderAt('/apps/strm')
  await screen.findByText('Wrote 12 files.')
  fireEvent.click(within(rowNamed('Export')).getByRole('switch'))
  expect(await within(rowNamed('Folder')).findByText('The export needs a folder.')).toBeTruthy()
  expect(within(rowNamed('Export')).queryByRole('alert')).toBeNull()
  expect(within(rowNamed('Export')).getByRole('switch').getAttribute('aria-checked')).toBe('false')
})

test('a refused base URL names the setting in words', async () => {
  patchAnswer = () => refuse(400, 'invalid_value', { key: 'KOWNIP_EXPORT_STRM_BASE_URL', reason: 'KOWNIP_EXPORT_STRM_BASE_URL must be an http or https URL' })
  renderAt('/apps/strm')
  const input = within(await screen.findByText('Base URL', { selector: '.kow-set-name' }).then((n) => n.closest('li')!)).getByRole('textbox')
  fireEvent.change(input, { target: { value: 'kownip:8080' } })
  fireEvent.blur(input)
  expect(await within(rowNamed('Base URL')).findByText('The base URL must be an http or https URL.')).toBeTruthy()
  expect(input.getAttribute('aria-invalid')).toBe('true')
})

test('Rebuild now starts a pass (202), and says the export is off on 409', async () => {
  settings = settings.map((s) => (s.key === 'KOWNIP_EXPORT_STRM_ENABLED' ? { ...s, value: 'true' } : s))
  renderAt('/apps/strm')
  await screen.findByText('Wrote 12 files.')
  const button = screen.getByRole('button', { name: 'Rebuild now' }) as HTMLButtonElement
  expect(button.disabled).toBe(false)
  fireEvent.click(button)
  await waitFor(() => expect(sent('POST /api/v1/admin/exports/strm/rebuild')).toHaveLength(1))
  expect(await screen.findByText('The export is running.')).toBeTruthy()

  rebuildAnswer = () => refuse(409, 'export_off')
  fireEvent.click(screen.getByRole('button', { name: 'Rebuild now' }))
  expect(await screen.findByText('The export is off. Turn it on first.')).toBeTruthy()
})

test('a revoked export key is named, with the reason the export writes nothing', async () => {
  settings = settings.map((s) => (s.key === 'KOWNIP_EXPORT_STRM_KEY' ? { ...s, value: 'k-old' } : s))
  strmStatus = { state: 'error', message: 'The access key is revoked or unknown, or its user is disabled; nothing was written.', files_written: 0, files_removed: 0, errors: 0 }
  renderAt('/apps/strm')
  expect(await screen.findByText(/nothing was written/)).toBeTruthy()
  expect(screen.getByText('Failed')).toBeTruthy()
  expect(await within(rowNamed('Access key')).findByText(/This key is revoked/)).toBeTruthy()
  expect(within(rowNamed('Access key')).getByRole('button', { name: 'Access key: Old Plex (linus) · revoked' })).toBeTruthy()
})

/* WebDAV */

test('the address is the public URL plus /dav/library/, with no warning on https', async () => {
  renderAt('/apps/webdav')
  expect((await screen.findByLabelText('WebDAV address')).textContent).toBe('https://media.example.com/dav/library/')
  expect(screen.getByRole('button', { name: 'Copy address' })).toBeTruthy()
  expect(screen.getByText('Anything')).toBeTruthy()
  expect(screen.getByText(/An access key's secret/)).toBeTruthy()
  expect(screen.getByRole('link', { name: 'Make an access key' }).getAttribute('href')).toContain('/apps/keys')
  expect(screen.queryByText(/does not use HTTPS/)).toBeNull()
})

test('with no public URL the address is this page\'s origin, and http shows the warning', async () => {
  settings = settings.filter((s) => s.key !== 'KOWNIP_SERVER_PUBLIC_URL')
  renderAt('/apps/webdav')
  expect((await screen.findByLabelText('WebDAV address')).textContent).toBe(`${window.location.origin}/dav/library/`)
  expect(window.location.origin.startsWith('http:')).toBe(true)
  expect(screen.getByText(/does not use HTTPS/)).toBeTruthy()
})

test('an http public URL shows the warning', async () => {
  settings = settings.map((s) => (s.key === 'KOWNIP_SERVER_PUBLIC_URL' ? { ...s, value: 'http://kownip.lan:8080/' } : s))
  renderAt('/apps/webdav')
  expect((await screen.findByLabelText('WebDAV address')).textContent).toBe('http://kownip.lan:8080/dav/library/')
  expect(screen.getByText(/does not use HTTPS/)).toBeTruthy()
})

test('the switch turns the share on', async () => {
  renderAt('/apps/webdav')
  await screen.findByLabelText('WebDAV address')
  fireEvent.click(within(rowNamed('WebDAV')).getByRole('switch'))
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_EXPORT_WEBDAV_ENABLED: 'true' })
  await waitFor(() => expect(within(rowNamed('WebDAV')).getByRole('switch').getAttribute('aria-checked')).toBe('true'))
})

/* Local mount */

const MOUNT_PATH = 'KOWNIP_EXPORT_MOUNT_PATH'
const pathField = () => within(rowNamed('Mount the library at')).getByRole('textbox')
const withSetting = (k: string, value: string) => { settings = settings.map((s) => (s.key === k ? { ...s, value, source: 'stored' } : s)) }

test('the local mount starts off: no key, no folder, the NFS export off, and a setup note', async () => {
  renderAt('/apps/mount')
  expect(await screen.findByText('Off', { selector: '.oa-status-head .pill' })).toBeTruthy()
  expect(within(rowNamed('Access key')).getByText('Required')).toBeTruthy()
  expect(pathField().getAttribute('placeholder')).toBe('/Users/you/kownip')
  expect((pathField() as HTMLInputElement).value).toBe('')
  expect(within(rowNamed('NFS export')).getByRole('switch').getAttribute('aria-checked')).toBe('false')
  expect(within(rowNamed('NFS export')).getByText('Off', { selector: '.pill' })).toBeTruthy()
  expect(within(rowNamed('Port')).getByRole('textbox').getAttribute('placeholder')).toBe('11111')
  expect(screen.getByText(/macOS, kownip mounts the library through this export/)).toBeTruthy()
  expect(screen.getByText(/setup steps for each platform/)).toBeTruthy()
})

test('the key picker shows keys by name, hides revoked ones, and stores the id', async () => {
  renderAt('/apps/mount')
  fireEvent.click(await screen.findByRole('button', { name: 'Access key: Choose a key' }))
  expect(screen.queryByRole('menuitemradio', { name: /Old Plex/ })).toBeNull()
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Jellyfin (linus)' }))
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_EXPORT_MOUNT_KEY: 'k-jelly' })
  expect(await screen.findByRole('button', { name: 'Access key: Jellyfin (linus)' })).toBeTruthy()
})

test('with no usable key, the key row links to Access keys', async () => {
  keys = keys.filter((k) => k.revoked_at)
  renderAt('/apps/mount')
  await screen.findByText('Access key', { selector: '.kow-set-name' })
  expect(await within(rowNamed('Access key')).findByText(/No access keys yet/)).toBeTruthy()
  expect(within(rowNamed('Access key')).getByRole('link', { name: 'Make an access key' }).getAttribute('href')).toContain('/apps/keys')
})

test('saves the folder on Enter, and asks for the mount state again', async () => {
  renderAt('/apps/mount')
  await screen.findByText('Off', { selector: '.oa-status-head .pill' })
  const before = sent('GET /api/v1/admin/schedules').length
  fireEvent.change(pathField(), { target: { value: ' /Users/ada/kownip ' } })
  fireEvent.keyDown(pathField(), { key: 'Enter' })
  fireEvent.blur(pathField())
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ [MOUNT_PATH]: '/Users/ada/kownip' })
  expect(await within(rowNamed('Mount the library at')).findByText('Saved')).toBeTruthy()
  await waitFor(() => expect(sent('GET /api/v1/admin/schedules').length).toBeGreaterThan(before))
})

test('clearing the folder stops mounting', async () => {
  withSetting(MOUNT_PATH, '/Users/ada/kownip')
  mountStatus = { state: 'mounted', path: '/Users/ada/kownip', since: new Date().toISOString(), error: null, note: null, last_error: null, last_error_at: null }
  renderAt('/apps/mount')
  await screen.findByText('Mounted')
  expect((pathField() as HTMLInputElement).value).toBe('/Users/ada/kownip')
  fireEvent.change(pathField(), { target: { value: '' } })
  fireEvent.blur(pathField())
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ [MOUNT_PATH]: null })
})

test('the NFS switch and the port save; a port that is not a number is not sent', async () => {
  withSetting('KOWNIP_EXPORT_MOUNT_KEY', 'k-jelly')
  renderAt('/apps/mount')
  await screen.findByText('Off', { selector: '.oa-status-head .pill' })
  fireEvent.click(within(rowNamed('NFS export')).getByRole('switch'))
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH /api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_EXPORT_NFS_ENABLED: 'true' })
  await waitFor(() => expect(within(rowNamed('NFS export')).getByRole('switch').getAttribute('aria-checked')).toBe('true'))

  const port = within(rowNamed('Port')).getByRole('textbox')
  fireEvent.change(port, { target: { value: 'abc' } })
  fireEvent.blur(port)
  expect(await within(rowNamed('Port')).findByText('Enter a whole number.')).toBeTruthy()
  expect(sent('PATCH /api/v1/admin/config')).toHaveLength(1)
  fireEvent.change(port, { target: { value: '12049' } })
  fireEvent.blur(port)
  await waitFor(() => expect(sent('PATCH /api/v1/admin/config')).toHaveLength(2))
  expect(sent('PATCH /api/v1/admin/config')[1]!.body).toEqual({ KOWNIP_EXPORT_NFS_PORT: 12049 })
})

test('turning the NFS export on without a key shows the refusal under the key', async () => {
  patchAnswer = (body) => ('KOWNIP_EXPORT_NFS_ENABLED' in body
    ? refuse(400, 'invalid_value', { key: 'KOWNIP_EXPORT_MOUNT_KEY', reason: 'the NFS export needs an access key' })
    : undefined)
  renderAt('/apps/mount')
  await screen.findByText('Off', { selector: '.oa-status-head .pill' })
  fireEvent.click(within(rowNamed('NFS export')).getByRole('switch'))
  expect(await within(rowNamed('Access key')).findByText('The NFS export needs an access key.')).toBeTruthy()
  expect(within(rowNamed('NFS export')).queryByRole('alert')).toBeNull()
})

test('a refused folder shows what is missing under the folder, in plain words', async () => {
  patchAnswer = () => refuse(400, 'invalid_value', {
    key: MOUNT_PATH,
    reason: 'mounting the library needs the NFS export on (KOWNIP_EXPORT_NFS_ENABLED) and a mount key (KOWNIP_EXPORT_MOUNT_KEY)',
  })
  renderAt('/apps/mount')
  await screen.findByText('Off', { selector: '.oa-status-head .pill' })
  fireEvent.change(pathField(), { target: { value: '/Users/ada/kownip' } })
  fireEvent.blur(pathField())
  expect(await within(rowNamed('Mount the library at')).findByText('Mounting the library needs the NFS export on and a mount key.')).toBeTruthy()
  expect(pathField().getAttribute('aria-invalid')).toBe('true')
})

test('a listening export shows its port; a failed one shows why', async () => {
  withSetting('KOWNIP_EXPORT_NFS_ENABLED', 'true')
  nfsListener = { listening: true, port: 11111, error: null }
  renderAt('/apps/mount')
  expect(await screen.findByText('Listening on port 11111')).toBeTruthy()
  cleanup()
  nfsListener = { listening: false, port: 11111, error: 'address already in use' }
  renderAt('/apps/mount')
  expect(await screen.findByText('Not listening')).toBeTruthy()
  expect(within(rowNamed('NFS export')).getByText('Address already in use.')).toBeTruthy()
})

const since = new Date(Date.now() - 5 * 60_000).toISOString()
test.each([
  ['off', { state: 'off', path: null, error: null, note: null }, 'Off', []],
  ['mounting', { state: 'mounting', path: '/Users/ada/kownip', error: null, note: null }, 'Mounting', ['/Users/ada/kownip']],
  ['mounted', { state: 'mounted', path: '/Users/ada/kownip', error: null, note: null }, 'Mounted', ['/Users/ada/kownip']],
  ['mounted with a note', { state: 'mounted', path: '/home/ada/kownip', error: null, note: 'only the user kownip runs as can read the folder (no allow_other)' }, 'Mounted', ['Only the user kownip runs as can read the folder (no allow_other).']],
  ['error', { state: 'error', path: '/Users/ada/kownip', error: 'mount_nfs failed: permission denied', note: null }, 'Error', ['Mount_nfs failed: permission denied.']],
  ['unsupported', { state: 'unsupported', path: null, error: 'mounting the library is not supported on this platform yet', note: null }, 'Not supported', ['Mounting the library is not supported on this platform yet.']],
])('the mount state %s renders', async (_name, status, pill, texts) => {
  mountStatus = { since, last_error: null, last_error_at: null, ...status }
  renderAt('/apps/mount')
  expect(await screen.findByText(pill as string, { selector: '.oa-status-head .pill' })).toBeTruthy()
  expect(screen.getByText('5 min ago')).toBeTruthy()
  for (const text of texts as string[]) expect(screen.getByText(text)).toBeTruthy()
})

test('a mount that recovered still shows its last error', async () => {
  mountStatus = { state: 'mounted', path: '/Users/ada/kownip', since, error: null, note: null, last_error: 'the folder did not answer', last_error_at: since }
  renderAt('/apps/mount')
  expect(await screen.findByText(/Last error, 5 min ago: The folder did not answer\./)).toBeTruthy()
})

/* Changes that need a recent sign-in */

/** Puts the recent-sign-in check in front of the fake server, for new keys and the .strm base URL and key. */
function oldSignIn() {
  const check = withRecentSignInCheck(globalThis.fetch as (url: string, init?: RequestInit) => Promise<Response>, (method, path, body) =>
    (method === 'POST' && path === '/api/v1/admin/access-keys')
    || (method === 'PATCH' && path === '/api/v1/admin/config' && ['KOWNIP_EXPORT_STRM_BASE_URL', 'KOWNIP_EXPORT_STRM_KEY'].some((k) => k in (body as object))))
  vi.stubGlobal('fetch', check.fetch)
  return check.state
}

async function fillNewKey() {
  const form = await openCreate()
  await waitFor(() => expect(within(form).getByRole('option', { name: 'Ada (ada)' })).toBeTruthy())
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Infuse' } })
  fireEvent.change(within(form).getByLabelText('User'), { target: { value: 'u-ada' } })
  fireEvent.click(screen.getByRole('button', { name: 'Make key' }))
  return form
}

test("a new key after an old sign-in: Confirm it's you, then the same request again and the secret", async () => {
  const state = oldSignIn()
  await fillNewKey()
  await confirmItsMe()
  const dialog = await screen.findByRole('alertdialog')
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('ksk_secret-shown-once')
  expect(state.guardedCalls).toEqual(['POST /api/v1/admin/access-keys', 'POST /api/v1/admin/access-keys'])
  // The refused request never reaches the fake server behind the check; the one sent again does, with the same body.
  expect(sent('POST /api/v1/admin/access-keys').map((c) => c.body)).toEqual([{ name: 'Infuse', user_id: 'u-ada' }])
})

test('a new key after an old sign-in, then Cancel: the form keeps its values and shows no error', async () => {
  const state = oldSignIn()
  const form = await fillNewKey()
  await cancelConfirm()
  expect(within(form).getByLabelText('Name')).toHaveValue('Infuse')
  expect(within(form).getByLabelText('User')).toHaveValue('u-ada')
  expect(within(form).queryByRole('alert')).toBeNull()
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(screen.getByRole('button', { name: 'Make key' })).toBeEnabled()
  expect(state.guardedCalls).toHaveLength(1)
})

test("the .strm base URL after an old sign-in: Confirm it's you saves it; Cancel keeps the typed text", async () => {
  const state = oldSignIn()
  renderAt('/apps/strm')
  const input = within(await screen.findByText('Base URL', { selector: '.kow-set-name' }).then((n) => n.closest('li')!)).getByRole('textbox')
  fireEvent.change(input, { target: { value: 'https://strm.example.com' } })
  fireEvent.blur(input)
  await cancelConfirm()
  expect(input).toHaveValue('https://strm.example.com')
  expect(within(rowNamed('Base URL')).queryByRole('alert')).toBeNull()

  fireEvent.keyDown(input, { key: 'Enter' })
  fireEvent.blur(input)
  await confirmItsMe()
  expect(await within(rowNamed('Base URL')).findByText('Saved')).toBeTruthy()
  expect(state.guardedCalls).toHaveLength(3)
})
