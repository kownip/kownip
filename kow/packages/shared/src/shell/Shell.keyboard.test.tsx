import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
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

test('Escape in a text field stays on the page; on a switch it leaves', () => {
  const exit = vi.fn()
  render(<MemoryRouter><Shell groups={[]} exit={{ href: '#/', label: 'Back', onSelect: exit }} exitOnEscape
    brandHref="#/" brandLabel="Home" account={null}><input aria-label="Delay" /><input type="checkbox" aria-label="On" /></Shell></MemoryRouter>)
  fireEvent.keyDown(screen.getByLabelText('Delay'), { key: 'Escape' })
  expect(exit).not.toHaveBeenCalled()
  fireEvent.keyDown(screen.getByLabelText('On'), { key: 'Escape' })
  expect(exit).toHaveBeenCalledOnce()
})

test('on a page below another, Escape goes up to it instead of leaving', () => {
  const exit = vi.fn()
  const up = vi.fn()
  const view = render(<MemoryRouter><Shell groups={[]} exit={{ href: '#/', label: 'Back', onSelect: exit }} exitOnEscape up={up}
    brandHref="#/" brandLabel="Home" account={null} /></MemoryRouter>)
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(up).toHaveBeenCalledOnce()
  expect(exit).not.toHaveBeenCalled()
  view.unmount()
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


test('selecting a library entry keeps keyboard focus on that entry', async () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  render(<MemoryRouter initialEntries={['/library']}><Shell groups={[[
    { to: '/library', label: 'Library', icon: null, sub: <nav aria-label="Libraries"><Link to="/library/one">One</Link></nav> },
    { to: '/queue', label: 'Queue', icon: null },
  ]]} brandHref="#/" brandLabel="Home" account={null}><LocationProbe /></Shell></MemoryRouter>)
  const entry = screen.getByRole('link', { name: 'One' })
  entry.focus()
  fireEvent.keyDown(entry, { key: ' ' })
  await waitFor(() => expect(screen.getByTestId('location').textContent).toBe('/library/one'))
  await waitFor(() => expect(entry).toHaveFocus())
  fireEvent.keyDown(entry, { key: 'ArrowDown' })
  expect(screen.getByRole('link', { name: 'Queue' })).toHaveFocus()
})
