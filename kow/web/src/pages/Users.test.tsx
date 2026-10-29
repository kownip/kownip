import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'
import { resetUsersFixture } from '../api/users'

beforeEach(() => {
  localStorage.clear()
  resetUsersFixture()
  // The shell asks moss for things this page does not use; a 404 for each is fine.
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 404 })))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderUsers() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/users']}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const table = () => screen.getByRole('table', { name: 'Users' })
const rowOf = (name: string) => within(table()).getByText(name).closest('tr')!
const toolbar = () => screen.getByRole('toolbar', { name: 'User actions' })
const openRowMenu = (name: string) => {
  fireEvent.click(within(rowOf(name)).getByRole('button', { name: `Actions for ${name}` }))
}

test('lists everyone, says who sees nothing, and marks you', async () => {
  renderUsers()
  await screen.findByText('Linus')

  expect(within(toolbar()).getByText('6 users · 2 admins · 1 sees nothing yet')).toBeTruthy()
  expect(within(rowOf('Guest')).getByText('No access')).toBeTruthy()
  expect(within(rowOf('Ada Lovelace')).getByText('You')).toBeTruthy()
  expect(within(rowOf('Ada Lovelace')).getByText('Admin')).toBeTruthy()
  expect(within(rowOf('Linus')).getByText('family')).toBeTruthy()
  expect(within(rowOf('Tim')).getByText('Disabled')).toBeTruthy()
  expect(within(rowOf('Guest')).getByText('Never')).toBeTruthy()
})

test('the No access filter lists the enabled people with nothing, not the disabled', async () => {
  renderUsers()
  await screen.findByText('Linus')

  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Filter users' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /No access/ }))

  const rows = within(table()).getAllByRole('row').slice(1)
  expect(rows).toHaveLength(1)
  expect(within(rows[0]!).getByText('Guest')).toBeTruthy()
})

test('adding a user checks the username before asking moss, then shows moss refusing a taken one', async () => {
  renderUsers()
  await screen.findByText('Linus')

  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Add user' }))
  const form = await screen.findByRole('form', { name: 'Add user' })
  fireEvent.change(within(form).getByLabelText('Username'), { target: { value: 'Bad Name' } })
  fireEvent.change(within(form).getByLabelText('Display name'), { target: { value: 'Someone' } })
  fireEvent.change(within(form).getByLabelText('Password'), { target: { value: 'correct horse battery' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add user' }))
  expect((await within(form).findAllByRole('alert'))[0]!.textContent).toMatch(/3 to 32 characters/)

  fireEvent.change(within(form).getByLabelText('Username'), { target: { value: 'linus' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add user' }))
  const taken = await within(form).findByText('That username is taken.')
  expect(within(form).getByLabelText('Username').getAttribute('aria-describedby')).toContain(taken.id)
})

test('a new user with no role is added and shows as having no access', async () => {
  renderUsers()
  await screen.findByText('Linus')

  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Add user' }))
  const form = await screen.findByRole('form', { name: 'Add user' })
  fireEvent.change(within(form).getByLabelText('Username'), { target: { value: 'newbie' } })
  fireEvent.change(within(form).getByLabelText('Display name'), { target: { value: 'Newbie' } })
  fireEvent.change(within(form).getByLabelText('Password'), { target: { value: 'correct horse battery' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add user' }))

  await waitFor(() => expect(within(rowOf('Newbie')).getByText('No access')).toBeTruthy())
  expect(within(toolbar()).getByText('7 users · 2 admins · 2 see nothing yet')).toBeTruthy()
})

test('removing your own admin role asks first and names the consequence', async () => {
  renderUsers()
  await screen.findByText('Linus')

  openRowMenu('Ada Lovelace')
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove admin' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Remove your own admin role?' })
  expect(dialog.textContent).toMatch(/until another admin gives the role back/)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove admin' }))

  await waitFor(() => expect(within(rowOf('Ada Lovelace')).queryByText('Admin')).toBeNull())
})

test("moss's last_admin refusal reaches the person as a sentence, and nothing changes", async () => {
  renderUsers()
  await screen.findByText('Linus')

  // Grace is the second admin; make Ada the only one first, then try to disable her.
  openRowMenu('Grace Hopper')
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove admin' }))
  await waitFor(() => expect(within(rowOf('Grace Hopper')).queryByText('Admin')).toBeNull())

  openRowMenu('Ada Lovelace')
  fireEvent.click(screen.getByRole('menuitem', { name: 'Disable' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Disable Ada Lovelace?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Disable' }))

  expect(await screen.findByText(/only enabled admin/)).toBeTruthy()
  expect(within(rowOf('Ada Lovelace')).queryByText('Disabled')).toBeNull()
})

test('enabling a disabled user needs no confirmation', async () => {
  renderUsers()
  await screen.findByText('Tim')

  openRowMenu('Tim')
  fireEvent.click(screen.getByRole('menuitem', { name: 'Enable' }))
  await waitFor(() => expect(within(rowOf('Tim')).queryByText('Disabled')).toBeNull())
})
