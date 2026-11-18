import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { Link, MemoryRouter, useLocation } from 'react-router'
import { Shell } from './Shell'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

test('Escape uses the exit action unless a menu or dialog is open', () => {
  const exit = vi.fn()
  const view = render(<MemoryRouter><Shell groups={[]} exit={{ href: '#/', label: 'Back', onSelect: exit }} exitOnEscape
    brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>)
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(exit).toHaveBeenCalledOnce()
  const dialog = document.createElement('div')
  dialog.setAttribute('role', 'dialog')
  document.body.append(dialog)
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(exit).toHaveBeenCalledOnce()
  dialog.remove()
  view.unmount()
})

test('arrow keys traverse open library entries and continue to the next rail item', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockImplementation(function (this: HTMLElement) {
    return (this.closest('[inert]') ? [] : [{}]) as unknown as DOMRectList
  })
  render(<MemoryRouter initialEntries={['/library']}><Shell
    groups={[[
      { to: '/library', label: 'Library', icon: null, sub: <nav aria-label="Libraries"><a href="#pinned">Pinned</a><a href="#all">All libraries</a><div inert><a href="#hidden">Hidden</a></div><a href="#server">Server</a></nav> },
      { to: '/shortcuts', label: 'Shortcuts', icon: null },
    ]]}
    brandHref="#/" brandLabel="Home" account={null}
  /></MemoryRouter>)
  const rail = screen.getByRole('navigation', { name: 'Main' })
  const library = within(rail).getByRole('link', { name: 'Library' })
  const pinned = within(rail).getByRole('link', { name: 'Pinned' })
  const all = within(rail).getByRole('link', { name: 'All libraries' })
  const server = within(rail).getByRole('link', { name: 'Server' })
  const shortcuts = within(rail).getByRole('link', { name: 'Shortcuts' })
  library.focus()
  for (const next of [pinned, all, server, shortcuts]) {
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
    expect(next).toHaveFocus()
  }
  fireEvent.keyDown(shortcuts, { key: 'ArrowUp' })
  expect(server).toHaveFocus()
})

test('starting arrow navigation selects the current visible library in the rail', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  render(<MemoryRouter initialEntries={['/library/anime']}><Shell
    groups={[[{ to: '/library', label: 'Library', icon: null, sub: <nav><a href="#hidden" aria-current="page" hidden>Hidden</a><a href="#anime" aria-current="page">Anime</a></nav> }]]}
    brandHref="#/" brandLabel="Home" account={null}
  /></MemoryRouter>)
  fireEvent.keyDown(document.body, { key: 'ArrowDown' })
  expect(screen.getByRole('link', { name: 'Anime' })).toHaveFocus()
})

test('left moves to the back link and then activates it, and right moves focus into the page', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  const exit = vi.fn()
  render(<MemoryRouter><Shell groups={[[{ to: '/one', label: 'One', icon: null }]]}
    exit={{ href: '#/', label: 'Back', onSelect: exit }} brandHref="#/" brandLabel="Home" account={null}>
    <button disabled>Unavailable</button><button>Page action</button>
  </Shell></MemoryRouter>)
  const link = screen.getByRole('link', { name: 'One' })
  link.focus()
  fireEvent.keyDown(link, { key: 'ArrowRight' })
  expect(screen.getByRole('button', { name: 'Page action' })).toHaveFocus()
  link.focus()
  fireEvent.keyDown(link, { key: 'ArrowLeft' })
  const backLink = screen.getByRole('link', { name: 'Back' })
  expect(backLink).toHaveFocus()
  expect(exit).not.toHaveBeenCalled()
  fireEvent.keyDown(backLink, { key: 'ArrowLeft' })
  expect(exit).toHaveBeenCalledOnce()
})

test('right focuses the page when it has no focusable controls', () => {
  render(<MemoryRouter><Shell groups={[[{ to: '/one', label: 'One', icon: null }]]}
    brandHref="#/" brandLabel="Home" account={null}>Page content</Shell></MemoryRouter>)
  const link = screen.getByRole('link', { name: 'One' })
  link.focus()
  fireEvent.keyDown(link, { key: 'ArrowRight' })
  expect(screen.getByRole('main')).toHaveFocus()
})

test('right enters the designated page content before header controls', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  render(<MemoryRouter><Shell groups={[[{ to: '/library', label: 'Library', icon: null }]]}
    brandHref="#/" brandLabel="Home" account={null}>
    <button>View</button><div data-rail-entry><button>First library</button></div>
  </Shell></MemoryRouter>)
  const library = screen.getByRole('link', { name: 'Library' })
  library.focus()
  fireEvent.keyDown(library, { key: 'ArrowRight' })
  expect(screen.getByRole('button', { name: 'First library' })).toHaveFocus()
})

test('number shortcuts remain available until Alt is released', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  const first = vi.fn()
  const second = vi.fn()
  render(<MemoryRouter><Shell groups={[[
    { to: '/one', label: 'One', icon: null, onSelect: first },
    { to: '/two', label: 'Two', icon: null, onSelect: second },
  ]]} brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>)
  fireEvent.keyDown(window, { key: 'Alt', altKey: true })
  fireEvent.keyDown(window, { key: '1', code: 'Digit1', altKey: true })
  fireEvent.keyDown(window, { key: '2', code: 'Digit2', altKey: true })
  expect(first).toHaveBeenCalledOnce()
  expect(second).toHaveBeenCalledOnce()
  expect(screen.getByRole('link', { name: 'Two' })).toHaveFocus()
  fireEvent.keyUp(window, { key: 'Alt', altKey: false })
  expect(document.querySelector('.side-rail-key-hint')).toBeNull()
})


test('Space activates the focused rail item', () => {
  const select = vi.fn()
  render(<MemoryRouter><Shell groups={[[{ to: '/one', label: 'One', icon: null, onSelect: select }]]}
    brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>)
  const link = screen.getByRole('link', { name: 'One' })
  link.focus()
  fireEvent.keyDown(link, { key: ' ' })
  expect(select).toHaveBeenCalledOnce()
})


test.each(['Preferences', 'System'])('Space restores focus to the current item in the %s shell', async (destination) => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  const shell = (next: boolean) => <MemoryRouter initialEntries={['/']}><Shell key={next ? 'next' : 'app'}
    groups={[[next ? { to: '/', label: 'Current section', icon: null } : { to: '/next', label: destination, icon: null, onSelect: () => change() }]]}
    brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>
  const change = () => rerender(shell(true))
  const { rerender } = render(shell(false))
  const link = screen.getByRole('link', { name: destination })
  link.focus()
  fireEvent.keyDown(link, { key: ' ' })
  await waitFor(() => expect(screen.getByRole('link', { name: 'Current section' })).toHaveFocus())
})


test('an arrow from the unfocused page starts on the current rail item', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  render(<MemoryRouter initialEntries={['/two']}><Shell groups={[[
    { to: '/one', label: 'One', icon: null }, { to: '/two', label: 'Two', icon: null },
  ]]} brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>)
  fireEvent.keyDown(document.body, { key: 'ArrowDown' })
  expect(screen.getByRole('link', { name: 'Two' })).toHaveFocus()
})


function LocationProbe() {
  return <output data-testid="location">{useLocation().pathname}</output>
}

test.each([['l', '/library'], ['h', '/']])('%s navigates directly to %s', async (key, path) => {
  render(<MemoryRouter initialEntries={['/preferences']}><Shell groups={[[{ to: '/preferences', label: 'Preferences', icon: null }]]}
    brandHref="#/" brandLabel="Home" account={null}><LocationProbe /></Shell></MemoryRouter>)
  fireEvent.keyDown(document.body, { key })
  await waitFor(() => expect(screen.getByTestId('location').textContent).toBe(path))
})

test('direct navigation shortcuts do not interrupt typing', () => {
  render(<MemoryRouter initialEntries={['/preferences']}><Shell groups={[]} brandHref="#/" brandLabel="Home" account={null}>
    <input aria-label="Search" /><LocationProbe />
  </Shell></MemoryRouter>)
  const input = screen.getByRole('textbox', { name: 'Search' })
  input.focus()
  fireEvent.keyDown(input, { key: 'l' })
  expect(screen.getByTestId('location')).toHaveTextContent('/preferences')
})


test('selecting a library entry keeps keyboard focus on that entry', async () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  render(<MemoryRouter initialEntries={['/library']}><Shell groups={[[
    { to: '/library', label: 'Library', icon: null, sub: <nav aria-label="Libraries"><Link to="/library/one">One</Link></nav> },
    { to: '/shortcuts', label: 'Shortcuts', icon: null },
  ]]} brandHref="#/" brandLabel="Home" account={null}><LocationProbe /></Shell></MemoryRouter>)
  const entry = screen.getByRole('link', { name: 'One' })
  entry.focus()
  fireEvent.keyDown(entry, { key: ' ' })
  await waitFor(() => expect(screen.getByTestId('location').textContent).toBe('/library/one'))
  await waitFor(() => expect(entry).toHaveFocus())
  fireEvent.keyDown(entry, { key: 'ArrowDown' })
  expect(screen.getByRole('link', { name: 'Shortcuts' })).toHaveFocus()
})
