import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { acquisitionClient } from '../../testAcquisition'

type Limits = { min: number; preferred: number | null; max: number | null }
interface FakeQuality { key: string; name: string; title: string; limits: Limits; defaults: Limits; customized: boolean }
interface FakeProfile { id: string; name: string; items: unknown[]; cutoff: number; upgrade_allowed: boolean; formats: unknown; scores: { format: string; score: number }[]; sizes?: unknown[]; created_at: string; updated_at: string }

const quality = (key: string, name: string, limits: Limits): FakeQuality => ({ key, name, title: name, limits, defaults: limits, customized: false })

/** moss's quality routes, in memory, with the refusals the real ones make. */
function fakeServer() {
  let qualities = [
    quality('sdtv', 'SDTV', { min: 2, preferred: 10, max: 40 }),
    quality('webdl-720p', 'WEBDL-720p', { min: 3, preferred: 15, max: 60 }),
    quality('webdl-1080p', 'WEBDL-1080p', { min: 4, preferred: 30, max: 120 }),
    quality('remux-2160p', 'Remux-2160p', { min: 50, preferred: 250, max: null }),
  ]
  let profiles: FakeProfile[] = [{
    id: 'p-hd', name: 'HD', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', cutoff: 1, upgrade_allowed: true, formats: { min: 0, cutoff: 0, min_upgrade: 1 }, scores: [],
    items: [{ qualities: ['sdtv'], allowed: false }, { qualities: ['webdl-1080p'], allowed: true }, { qualities: ['remux-2160p'], allowed: true }],
  }]
  let formats: { id: string; name: string; conditions: Record<string, unknown>[]; created_at: string; updated_at: string }[] = [{
    id: 'f-hdr', name: 'HDR', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    conditions: [{ type: 'title', pattern: 'HDR10', negate: false, required: false }],
  }]
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  const refuse = (status: number, code: string, details?: unknown) => json(status, { error: { code, message: code, ...(details ? { details } : {}) } })

  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : {}
    if (path === '/api/v1/admin/qualities') return json(200, { items: qualities })
    const t = path.match(/^\/api\/v1\/admin\/qualities\/([^/]+)\/title$/)
    if (t) {
      const found = qualities.find((x) => x.key === t[1])
      if (!found) return refuse(404, 'not_found')
      const text = String(body.title).trim()
      const next = { ...found, title: text || found.name }
      qualities = qualities.map((x) => (x.key === found.key ? next : x))
      return json(200, next)
    }
    const q = path.match(/^\/api\/v1\/admin\/qualities\/([^/]+)$/)
    if (q) {
      const found = qualities.find((x) => x.key === q[1])
      if (!found) return refuse(404, 'not_found')
      if (method === 'PUT') {
        const next = { ...found, limits: body, customized: JSON.stringify(body) !== JSON.stringify(found.defaults) }
        qualities = qualities.map((x) => (x.key === found.key ? next : x))
        return json(200, next)
      }
      qualities = qualities.map((x) => (x.key === found.key ? { ...x, limits: x.defaults, customized: false } : x))
      return new Response(null, { status: 204 })
    }
    if (path === '/api/v1/admin/custom-formats' && method === 'GET') return json(200, { items: formats })
    if (path === '/api/v1/admin/custom-formats' && method === 'POST') {
      if (formats.some((f) => f.name.toLowerCase() === body.name.toLowerCase())) return refuse(409, 'format_name_taken', { field: 'name' })
      const made = { ...body, id: `f-${formats.length}`, created_at: '2026-01-02T00:00:00Z', updated_at: '2026-01-02T00:00:00Z' }
      formats = [...formats, made]
      return json(201, made)
    }
    const f = path.match(/^\/api\/v1\/admin\/custom-formats\/([^/]+)$/)
    if (f) {
      const found = formats.find((x) => x.id === f[1])
      if (!found) return refuse(404, 'not_found')
      if (method === 'PUT') {
        const next = { ...found, ...body }
        formats = formats.map((x) => (x.id === found.id ? next : x))
        return json(200, next)
      }
      formats = formats.filter((x) => x.id !== found.id)
      profiles = profiles.map((x) => ({ ...x, scores: x.scores.filter((sc) => sc.format !== found.id) }))
      return new Response(null, { status: 204 })
    }
    if (path === '/api/v1/admin/custom-format-tests') {
      const draft = body.format as { conditions: { pattern?: string }[] } | undefined
      const hit = draft?.conditions.some((c) => c.pattern && new RegExp(c.pattern, 'i').test(body.name))
      return json(200, {
        parsed: { title: 'The Movie', year: 2020, quality: 'webdl-1080p', source: 'web-dl', resolution: 1080, modifier: 'none', group: 'GRP', edition: null, languages: [], release_type: null },
        matches: [], draft_matches: Boolean(hit), profiles: [],
      })
    }
    if (path === '/api/v1/admin/quality-profiles' && method === 'GET') return json(200, { items: profiles })
    if (path === '/api/v1/admin/quality-profiles' && method === 'POST') {
      if (profiles.some((p) => p.name.toLowerCase() === body.name.toLowerCase())) return refuse(409, 'profile_name_taken', { field: 'name' })
      const made = { ...body, id: `p-${profiles.length}`, created_at: '2026-01-02T00:00:00Z', updated_at: '2026-01-02T00:00:00Z' }
      profiles = [...profiles, made]
      return json(201, made)
    }
    const p = path.match(/^\/api\/v1\/admin\/quality-profiles\/([^/]+)$/)
    if (p) {
      const found = profiles.find((x) => x.id === p[1])
      if (!found) return refuse(404, 'not_found')
      if (method === 'PUT') {
        const next = { ...found, ...body }
        profiles = profiles.map((x) => (x.id === found.id ? next : x))
        return json(200, next)
      }
      if (method === 'DELETE') {
        profiles = profiles.filter((x) => x.id !== found.id)
        return new Response(null, { status: 204 })
      }
      return json(200, found)
    }
    return json(404, {})
  })
  return { fetcher, profiles: () => profiles, qualities: () => qualities, formats: () => formats }
}

let server: ReturnType<typeof fakeServer>
beforeEach(() => {
  localStorage.clear()
  server = fakeServer()
  vi.stubGlobal('fetch', server.fetcher)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderPage(area?: string) {
  const client = acquisitionClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(`/releases/${area ?? 'profiles'}`)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('lists each profile as a card with its status and allowed qualities, then an Add card', async () => {
  renderPage()
  const list = await screen.findByRole('list', { name: 'Quality profiles' })
  const card = within(list).getByRole('button', { name: 'Edit HD' }).closest('li')!
  expect(within(card).getByText('HD')).toBeTruthy()
  expect(within(card).getByText('Upgrades on')).toBeTruthy()
  const chips = within(card.querySelector<HTMLElement>('.card-chips')!)
  expect(chips.getByText('WEBDL-1080p')).toBeTruthy()
  expect(chips.getByText('Remux-2160p')).toBeTruthy()
  // SDTV is not allowed, so it is not shown.
  expect(chips.queryByText('SDTV')).toBeNull()
  expect(within(list).getByRole('button', { name: /Add profile/ })).toBeTruthy()
})

test('Clone opens a new profile that starts as a copy', async () => {
  renderPage()
  fireEvent.click(await screen.findByRole('button', { name: 'Clone HD' }))
  const form = await screen.findByRole('form', { name: 'Add quality profile' })
  expect((within(form).getByRole('textbox', { name: 'Name' }) as HTMLInputElement).value).toBe('HD - Copy')
})

test('adding a profile starts from every quality and saves it worst first', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: /Add profile/ }))
  const form = await screen.findByRole('form', { name: 'Add quality profile' })

  // An empty name is caught here, before any request.
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add profile' }))
  expect((await within(form).findByRole('alert')).textContent).toBe('Give the profile a name.')
  expect(server.profiles()).toHaveLength(1)

  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Anything' } })
  fireEvent.click(within(form).getByRole('checkbox', { name: 'Allow SDTV' }))
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add profile' }))
  await waitFor(() => expect(server.profiles()).toHaveLength(2))

  const made = server.profiles()[1]!
  expect(made.name).toBe('Anything')
  expect((made.items as { qualities: string[] }[])[0]!.qualities).toEqual(['sdtv'])
  expect(made.items).toHaveLength(4)
  expect(made.items[0]).toMatchObject({ allowed: true })
  expect(within(await screen.findByRole('list', { name: 'Quality profiles' })).getByText('Anything')).toBeTruthy()
})

test('Edit groups swaps the ticks for group tools, and Done editing groups brings them back', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  expect(within(form).queryByRole('button', { name: /^Make .* a group$/ })).toBeNull()
  expect(within(form).getByRole('checkbox', { name: 'Allow Remux-2160p' })).toBeTruthy()
  fireEvent.click(within(form).getByRole('button', { name: 'Edit groups' }))
  expect(within(form).queryByRole('checkbox', { name: 'Allow Remux-2160p' })).toBeNull()
  fireEvent.click(within(form).getByRole('button', { name: 'Make Remux-2160p a group' }))
  expect((within(form).getByLabelText('Group name for Remux-2160p') as HTMLInputElement).value).toBe('Remux-2160p')
  expect(within(form).getByRole('list', { name: 'Qualities in Remux-2160p' })).toBeTruthy()
  fireEvent.click(within(form).getByRole('button', { name: 'Ungroup Remux-2160p' }))
  expect(within(form).queryByRole('list', { name: 'Qualities in Remux-2160p' })).toBeNull()
  fireEvent.click(within(form).getByRole('button', { name: 'Done editing groups' }))
  expect(within(form).getByRole('checkbox', { name: 'Allow Remux-2160p' })).toBeTruthy()
})

test('a name another profile has shows beside the Name field', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: /Add profile/ }))
  const form = await screen.findByRole('form', { name: 'Add quality profile' })
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'hd' } })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add profile' }))
  expect(await within(form).findByText('Another profile has that name.')).toBeTruthy()
  expect(server.profiles()).toHaveLength(1)
})

test('editing keeps the order moss stores: refusing the cutoff moves it, moving an item moves it', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  expect(within(form).getByRole('button', { name: 'Upgrade until: WEBDL-1080p' })).toBeTruthy()

  fireEvent.keyDown(within(form).getByRole('button', { name: 'Move WEBDL-1080p' }), { key: 'ArrowUp' })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.profiles()[0]!.items.map((i) => (i as { qualities: string[] }).qualities[0])).toEqual(['sdtv', 'remux-2160p', 'webdl-1080p']))
  // The cutoff stays on WEBDL-1080p: it is now the last (best) item.
  expect(server.profiles()[0]!.cutoff).toBe(2)
})

test('deleting a profile asks first and names it', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(screen.getByRole('button', { name: 'Delete HD' }))
  expect(server.profiles()).toHaveLength(1)
  const dialog = await screen.findByRole('alertdialog', { name: 'Delete HD?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(server.profiles()).toHaveLength(0))
  expect(form.isConnected).toBe(false)
})

test('sizes list the best quality first and save a field when focus leaves the row', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const titles = within(list).getAllByText(/^(SDTV|WEBDL-720p|WEBDL-1080p|Remux-2160p)$/).map((e) => e.textContent)
  expect(titles).toEqual(['Remux-2160p', 'WEBDL-1080p', 'WEBDL-720p', 'SDTV'])

  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  const max = within(row).getByLabelText('Maximum')
  fireEvent.change(max, { target: { value: '90' } })
  expect(server.qualities()[2]!.limits.max).toBe(120)
  fireEvent.blur(max)
  await waitFor(() => expect(server.qualities()[2]!.limits.max).toBe(90))
  expect(await within(row).findByText('Saved')).toBeTruthy()
  expect(within(row).getByRole('button', { name: 'Reset WEBDL-1080p to default' })).toHaveProperty('disabled', false)
})

test('a quality title saves when focus leaves it, and an empty one goes back to the name', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  const field = within(row).getByLabelText('Title for WEBDL-1080p') as HTMLInputElement
  expect(field.value).toBe('WEBDL-1080p')
  fireEvent.change(field, { target: { value: 'Web 1080' } })
  expect(server.qualities()[2]!.title).toBe('WEBDL-1080p')
  fireEvent.blur(field)
  await waitFor(() => expect(server.qualities()[2]!.title).toBe('Web 1080'))
  expect(await within(row).findByText('Saved')).toBeTruthy()

  fireEvent.change(field, { target: { value: '  ' } })
  fireEvent.blur(field)
  await waitFor(() => expect(server.qualities()[2]!.title).toBe('WEBDL-1080p'))
  await waitFor(() => expect(field.value).toBe('WEBDL-1080p'))
})

test('the sizes tab no longer says that file naming is not built', async () => {
  renderPage('sizes')
  await screen.findByRole('list', { name: 'File size limits' })
  expect(screen.queryByText('Not built yet')).not.toBeInTheDocument()
})

test('a wrong size stays in the field with the reason and sends nothing', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  const min = within(row).getByLabelText('Minimum')
  fireEvent.change(min, { target: { value: '500' } })
  fireEvent.blur(min)
  expect((await within(row).findByRole('alert')).textContent).toBe('The minimum is above the preferred size.')
  expect((min as HTMLInputElement).value).toBe('500')
  expect(server.qualities()[2]!.limits.min).toBe(4)
})

test('resetting a size puts the default back', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('SDTV').closest('li')!
  const max = within(row).getByLabelText('Maximum')
  fireEvent.change(max, { target: { value: '25' } })
  fireEvent.blur(max)
  await waitFor(() => expect(server.qualities()[0]!.customized).toBe(true))
  fireEvent.click(await within(row).findByRole('button', { name: 'Reset SDTV to default' }))
  await waitFor(() => expect(server.qualities()[0]!.customized).toBe(false))
  await waitFor(() => expect((within(row).getByLabelText('Maximum') as HTMLInputElement).value).toBe('40'))
})

test('each limit shows a size per hour, with 60, 90 and 120 minutes in its tip', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('Remux-2160p').closest('li')!
  // Minimum 50, preferred 250 and no maximum, in MB per minute.
  expect(within(row).getByText(/^2\.9 GB\/h/)).toBeTruthy()
  expect(within(row).getByText(/^14\.6 GB\/h/)).toBeTruthy()
  expect(within(row).getByText(/^Unlimited/)).toBeTruthy()
  expect(within(row).getByText('120 min: 5.9 GB')).toBeTruthy()
  expect(within(row).getByText('No limit for any runtime')).toBeTruthy()
  expect(screen.getByText(/kownip multiplies it by the runtime/)).toBeTruthy()
})

test('Reset all asks first, then puts every changed size back', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  expect(screen.getByRole('button', { name: 'Reset all' })).toHaveProperty('disabled', true)
  for (const name of ['SDTV', 'WEBDL-720p']) {
    const max = within(within(list).getByText(name).closest('li')!).getByLabelText('Maximum')
    fireEvent.change(max, { target: { value: '25' } })
    fireEvent.blur(max)
  }
  await waitFor(() => expect(server.qualities().filter((q) => q.customized)).toHaveLength(2))
  fireEvent.click(await screen.findByRole('button', { name: 'Reset all' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Reset every size?' })
  expect(server.qualities().filter((q) => q.customized)).toHaveLength(2)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Reset all' }))
  await waitFor(() => expect(server.qualities().filter((q) => q.customized)).toHaveLength(0))
})

test('a load failure says so and offers Retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 500 })))
  renderPage()
  expect((await screen.findByRole('alert')).textContent).toMatch(/Couldn't load the quality profiles/)
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})

/** The top dialog: the one opened last. A condition view replaces the format in the format dialog, so its buttons are
    in that dialog's footer. */
const conditionDialog = () => {
  const dialogs = screen.getAllByRole('dialog')
  return within(dialogs[dialogs.length - 1]!)
}
/** The condition view's fields. The hidden format form has fields with the same labels. */
const conditionForm = async () => within(await screen.findByRole('form', { name: 'Condition' }))

test('the Formats tab lists each format as a card with its condition count and a chip per condition', async () => {
  renderPage('formats')
  const list = await screen.findByRole('list', { name: 'Custom formats' })
  const card = within(list).getByText('HDR').closest('li')!
  expect(within(card).getByText('1 condition')).toBeTruthy()
  expect(within(card).getByText('HDR10')).toBeTruthy()
  expect(within(card).getByRole('button', { name: 'Clone HDR' })).toBeTruthy()
  expect(within(card).getByRole('button', { name: 'Export HDR' })).toBeTruthy()
})

test('adding a format sends its conditions and a name another format has is refused beside the field', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: /Add format/ }))
  const form = await screen.findByRole('form', { name: 'Add custom format' })

  // The name is checked before any request.
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add format' }))
  expect((await within(form).findByRole('alert')).textContent).toMatch(/name/i)
  expect(server.formats()).toHaveLength(1)

  // The condition is set in its own dialog.
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 1' }))
  fireEvent.change(await conditionDialog().findByLabelText('Pattern'), { target: { value: 'DV' } })
  fireEvent.click(conditionDialog().getByRole('switch', { name: 'Required' }))
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Save' }))
  expect(within(form).getByText('DV')).toBeTruthy()
  expect(within(form).getByText('Required')).toBeTruthy()

  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'hdr' } })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add format' }))
  expect(await within(form).findByText('Another format has that name.')).toBeTruthy()

  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Dolby Vision' } })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add format' }))
  await waitFor(() => expect(server.formats()).toHaveLength(2))
  expect(server.formats()[1]).toMatchObject({ name: 'Dolby Vision', conditions: [{ type: 'title', pattern: 'DV', required: true, negate: false }] })
  expect(within(await screen.findByRole('list', { name: 'Custom formats' })).getByText('Dolby Vision')).toBeTruthy()
})

test('a condition can be added by type, cloned, retyped and deleted', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HDR' }))
  const form = await screen.findByRole('form', { name: 'Edit HDR' })

  // The back arrow goes from a condition view to the format.
  fireEvent.click(within(form).getByRole('button', { name: /Add condition/ }))
  expect(await conditionDialog().findByRole('heading', { name: 'Add condition' })).toBeTruthy()
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Back to the format' }))
  expect(await screen.findByRole('form', { name: 'Edit HDR' })).toBeTruthy()

  // Add: pick a type, then fill the new condition. It joins the format only on Add.
  fireEvent.click(within(form).getByRole('button', { name: /Add condition/ }))
  fireEvent.click(await conditionDialog().findByRole('button', { name: 'Release group' }))
  fireEvent.change(await conditionDialog().findByLabelText('Pattern'), { target: { value: 'GRP' } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Add' }))
  expect(within(form).getByRole('button', { name: 'Edit Condition 2' })).toBeTruthy()
  expect(within(form).getByText('GRP')).toBeTruthy()

  // Clone puts a copy right after.
  fireEvent.click(within(form).getByRole('button', { name: 'Clone Condition 2' }))
  expect(within(form).getByRole('button', { name: 'Edit Condition 3' })).toBeTruthy()

  // Retype: the value is reset for the new type.
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 3' }))
  fireEvent.click(await conditionDialog().findByRole('button', { name: 'Condition type: Release group' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Resolution' }))
  expect(conditionDialog().getByLabelText('Lines')).toBeTruthy()
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Cancel' }))
  expect(within(form).getAllByText('Release group')).toHaveLength(2)

  // Delete.
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 3' }))
  fireEvent.click(await conditionDialog().findByRole('button', { name: 'Delete' }))
  expect(within(form).queryByRole('button', { name: 'Edit Condition 3' })).toBeNull()
})

test('a condition name becomes the card title and chip, and goes to moss on save', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HDR' }))
  const form = await screen.findByRole('form', { name: 'Edit HDR' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 1' }))
  fireEvent.change((await conditionForm()).getByLabelText('Name'), { target: { value: 'Is HDR ten' } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Save' }))
  // The name is the card title; the value moves to a chip.
  expect(within(form).getByText('Is HDR ten')).toBeTruthy()
  expect(within(form).getByText('HDR10')).toBeTruthy()
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.formats()[0]!.conditions[0]).toMatchObject({ pattern: 'HDR10', name: 'Is HDR ten' }))
  // The format list shows the name on the chip.
  const list = await screen.findByRole('list', { name: 'Custom formats' })
  expect(within(list).getByText('Is HDR ten')).toBeTruthy()
})

test('a bad condition shows in its own dialog and changes nothing', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HDR' }))
  const form = await screen.findByRole('form', { name: 'Edit HDR' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 1' }))
  fireEvent.change(await conditionDialog().findByLabelText('Pattern'), { target: { value: '' } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Save' }))
  expect((await conditionDialog().findByRole('alert')).textContent).toMatch(/pattern/i)
  expect(server.formats()[0]!.conditions[0]).toMatchObject({ pattern: 'HDR10' })
})

test('trying a release name says whether the unsaved format matches', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HDR' }))
  const form = await screen.findByRole('form', { name: 'Edit HDR' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit Condition 1' }))
  fireEvent.change(await conditionDialog().findByLabelText('Pattern'), { target: { value: 'UHD' } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Save' }))
  const section = screen.getByRole('region', { name: 'Try a release' })
  fireEvent.change(within(section).getByLabelText('Release name'), { target: { value: 'The.Movie.2020.2160p.UHD-GRP' } })
  fireEvent.click(within(section).getByRole('button', { name: 'Test' }))
  expect(await within(section).findByText('This format matches.')).toBeTruthy()
  // Nothing was saved.
  expect(server.formats()[0]!.conditions[0]).toMatchObject({ pattern: 'HDR10' })
})

test('Clone opens a new format that starts as a copy', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Clone HDR' }))
  const form = await screen.findByRole('form', { name: 'Add custom format' })
  expect((within(form).getByLabelText('Name') as HTMLInputElement).value).toBe('HDR - Copy')
  expect(within(form).getByText('HDR10')).toBeTruthy()
})

test('Export shows the format as JSON and Import reads it into a new format', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Export HDR' }))
  const shown = (await screen.findByRole('textbox', { name: 'Format as JSON' })) as HTMLTextAreaElement
  expect(JSON.parse(shown.value)).toMatchObject({ name: 'HDR', conditions: [{ type: 'title', pattern: 'HDR10' }] })
  const text = shown.value
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Done' }))

  fireEvent.click(screen.getByRole('button', { name: /Add format/ }))
  const form = await screen.findByRole('form', { name: 'Add custom format' })
  fireEvent.click(screen.getByRole('button', { name: 'Import' }))
  fireEvent.change(await screen.findByRole('textbox', { name: 'Format as JSON' }), { target: { value: 'nope' } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Import' }))
  expect((await conditionDialog().findByRole('alert')).textContent).toBe('This is not JSON.')
  fireEvent.change(screen.getByRole('textbox', { name: 'Format as JSON' }), { target: { value: text.replace('HDR10', 'DV') } })
  fireEvent.click(conditionDialog().getByRole('button', { name: 'Import' }))
  await waitFor(() => expect((within(form).getByLabelText('Name') as HTMLInputElement).value).toBe('HDR'))
  expect(within(form).getByText('DV')).toBeTruthy()
})

test('deleting a format asks first and says its scores go', async () => {
  renderPage('formats')
  await screen.findByRole('list', { name: 'Custom formats' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HDR' }))
  await screen.findByRole('form', { name: 'Edit HDR' })
  fireEvent.click(screen.getByRole('button', { name: 'Delete HDR' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Delete HDR?' })
  expect(within(dialog).getByText(/score in every profile/)).toBeTruthy()
  fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(server.formats()).toHaveLength(0))
})

test('a profile takes a score for each format and the three limits', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  await within(form).findByLabelText('HDR')
  fireEvent.change(within(form).getByLabelText('HDR'), { target: { value: '50' } })
  fireEvent.change(within(form).getByLabelText('Minimum format score'), { target: { value: '-10' } })
  fireEvent.change(within(form).getByLabelText('Upgrade until format score'), { target: { value: '100' } })
  fireEvent.change(within(form).getByLabelText('Minimum format score increment'), { target: { value: '5' } })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.profiles()[0]!.scores).toEqual([{ format: 'f-hdr', score: 50 }]))
  expect(server.profiles()[0]!.formats).toEqual({ min: -10, cutoff: 100, min_upgrade: 5 })
})

test('a wrong limit stays in the form with the reason and sends nothing', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.change(within(form).getByLabelText('Minimum format score increment'), { target: { value: '0' } })
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  expect((await within(form).findAllByRole('alert'))[0]!.textContent).toBeTruthy()
  expect(server.profiles()[0]!.formats).toEqual({ min: 0, cutoff: 0, min_upgrade: 1 })
})

test('Edit sizes sets limits for one quality of a profile and Use default drops them', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit sizes' }))
  // The groups tool is off while sizes are edited, and the ticks are gone.
  expect(within(form).getByRole('button', { name: 'Edit groups' })).toHaveProperty('disabled', true)
  expect(within(form).queryByRole('checkbox', { name: 'Allow Remux-2160p' })).toBeNull()
  const list = within(form).getByRole('list', { name: 'Size limits of this profile' })
  expect(within(list).getAllByText(/^(SDTV|WEBDL-1080p|Remux-2160p)$/).map((e) => e.textContent)).toEqual(['Remux-2160p', 'WEBDL-1080p', 'SDTV'])

  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  expect(within(row).getByText('Default')).toBeTruthy()
  expect(within(row).getByRole('button', { name: 'Use the default sizes for WEBDL-1080p' })).toHaveProperty('disabled', true)
  const max = within(row).getByLabelText('Maximum')
  fireEvent.change(max, { target: { value: '200' } })
  fireEvent.blur(max)
  expect(await within(row).findByText('Custom for this profile')).toBeTruthy()
  // Nothing is sent until the profile is saved, and the global limits do not change.
  expect(server.profiles()[0]!.sizes).toBeUndefined()
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.profiles()[0]!.sizes).toEqual([{ quality: 'webdl-1080p', min: 4, preferred: 30, max: 200 }]))
  expect(server.qualities()[2]!.limits.max).toBe(120)

  // Open it again: the limits are there, and Use default clears them on the next save.
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const again = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(within(again).getByRole('button', { name: 'Edit sizes' }))
  const row2 = within(within(again).getByRole('list', { name: 'Size limits of this profile' })).getByText('WEBDL-1080p').closest('li')!
  expect((within(row2).getByLabelText('Maximum') as HTMLInputElement).value).toBe('200')
  fireEvent.click(within(row2).getByRole('button', { name: 'Use the default sizes for WEBDL-1080p' }))
  expect((within(row2).getByLabelText('Maximum') as HTMLInputElement).value).toBe('120')
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.profiles()[0]!.sizes).toEqual([]))
})

test('a wrong size in the profile editor stays in the field and is not saved', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit sizes' }))
  const row = within(within(form).getByRole('list', { name: 'Size limits of this profile' })).getByText('SDTV').closest('li')!
  const min = within(row).getByLabelText('Minimum')
  fireEvent.change(min, { target: { value: '99' } })
  fireEvent.blur(min)
  expect(await within(row).findByRole('alert')).toBeTruthy()
  expect(within(row).getByText('Default')).toBeTruthy()
})

test('a size refusal from moss shows under the quality it names', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(within(form).getByRole('button', { name: 'Edit sizes' }))
  server.fetcher.mockImplementationOnce(async () =>
    new Response(JSON.stringify({ error: { code: 'invalid_profile', message: 'SDTV: no.', details: { reason: 'invalid_size', quality: 'sdtv' } } }), { status: 400 }),
  )
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save' }))
  const row = within(within(form).getByRole('list', { name: 'Size limits of this profile' })).getByText('SDTV').closest('li')!
  expect((await within(row).findByRole('alert')).textContent).toBe('SDTV: no.')
})
