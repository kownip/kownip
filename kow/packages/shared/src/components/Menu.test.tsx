import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { Menu, type MenuEntry } from './Menu'

afterEach(() => {
  cleanup()
})

const plain: MenuEntry[] = [
  { label: 'Rename', onSelect: () => {} },
  { label: 'Duplicate', onSelect: () => {} },
  'separator',
  { label: 'Remove', onSelect: () => {} },
]

function toggle(label: string, checked: boolean, onSelect = vi.fn()) {
  return { label, checked, onSelect } satisfies MenuEntry
}

function renderMenu(items: MenuEntry[], props: Partial<Parameters<typeof Menu>[0]> = {}) {
  render(
    <Menu
      label="Panel"
      triggerClassName="icon-btn"
      triggerLabel="Open panel"
      items={items}
      {...props}
    >
      <span aria-hidden="true">☰</span>
    </Menu>,
  )
  return { trigger: screen.getByRole('button', { name: 'Open panel' }) }
}

test('plain entries are menuitems with no checked state, and a group label is not an item', () => {
  const { trigger } = renderMenu([
    { group: 'Columns' },
    { label: 'Rename', onSelect: () => {} },
  ])
  fireEvent.click(trigger)

  expect(screen.getByText('Columns')).toHaveAttribute('role', 'presentation')
  expect(screen.queryByRole('menuitem', { name: 'Columns' })).toBeNull()
  const rename = screen.getByRole('menuitem', { name: 'Rename' })
  expect(rename).not.toHaveAttribute('aria-checked')
  expect(rename).not.toHaveClass('selected')
})

test('a single-choice menu exposes menuitemradio and aria-checked, not aria-current', () => {
  const { trigger } = renderMenu(
    [toggle('Library', true), toggle('Kind', false)],
    { selection: 'single' },
  )
  fireEvent.click(trigger)

  const library = screen.getByRole('menuitemradio', { name: 'Library' })
  const kind = screen.getByRole('menuitemradio', { name: 'Kind' })
  expect(library).toHaveAttribute('aria-checked', 'true')
  expect(kind).toHaveAttribute('aria-checked', 'false')
  expect(library).toHaveClass('selected')
  expect(kind).not.toHaveClass('selected')
  expect(library).not.toHaveAttribute('aria-current')
})

test('keyboard opening can focus the selected item and navigate from it', () => {
  const { trigger } = renderMenu(
    [toggle('First', false), toggle('Current', true), toggle('Next', false)],
    { selection: 'single', focusSelectedOnKeyboardOpen: true },
  )
  fireEvent.click(trigger, { detail: 0 })
  const current = screen.getByRole('menuitemradio', { name: 'Current' })
  expect(current).toHaveFocus()
  fireEvent.keyDown(current, { key: 'ArrowDown' })
  expect(screen.getByRole('menuitemradio', { name: 'Next' })).toHaveFocus()
})

test('a multi-choice menu exposes menuitemcheckbox independently of closeOnSelect', () => {
  const { trigger } = renderMenu(
    [toggle('Library', true), toggle('Kind', false)],
    { selection: 'multiple', closeOnSelect: false },
  )
  fireEvent.click(trigger)

  expect(screen.getByRole('menuitemcheckbox', { name: 'Library' })).toHaveAttribute('aria-checked', 'true')
  expect(screen.getByRole('menuitemcheckbox', { name: 'Kind' })).toHaveAttribute('aria-checked', 'false')
})

test('a checklist stays open through several toggles and keeps focus on the toggled row', () => {
  const library = vi.fn()
  const kind = vi.fn()
  const { trigger } = renderMenu(
    [{ label: 'Library', checked: true, onSelect: library }, { label: 'Kind', checked: false, onSelect: kind }],
    { selection: 'multiple', closeOnSelect: false },
  )
  fireEvent.click(trigger)
  const libraryItem = screen.getByRole('menuitemcheckbox', { name: 'Library' })
  const kindItem = screen.getByRole('menuitemcheckbox', { name: 'Kind' })

  fireEvent.click(libraryItem)
  expect(library).toHaveBeenCalledTimes(1)
  expect(screen.getByRole('menu', { name: 'Panel' })).toBeInTheDocument()
  expect(libraryItem).toHaveFocus()

  fireEvent.click(kindItem)
  expect(kind).toHaveBeenCalledTimes(1)
  expect(screen.getByRole('menu', { name: 'Panel' })).toBeInTheDocument()
  expect(kindItem).toHaveFocus()
})

test('outside click and a second trigger click both close, and Escape returns focus', () => {
  const { trigger } = renderMenu(plain)

  fireEvent.click(trigger)
  expect(screen.getByRole('menu', { name: 'Panel' })).toBeInTheDocument()
  fireEvent.click(document.body)
  expect(screen.queryByRole('menu')).toBeNull()

  fireEvent.click(trigger)
  fireEvent.click(trigger)
  expect(screen.queryByRole('menu')).toBeNull()
  expect(trigger).toHaveFocus()

  fireEvent.click(trigger)
  const first = screen.getByRole('menuitem', { name: 'Rename' })
  first.focus()
  fireEvent.keyDown(first, { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(trigger).toHaveFocus()
})

test('an outside click can dismiss the menu and activate another control', () => {
  const onClick = vi.fn()
  render(<button onClick={onClick}>Pause</button>)
  const { trigger } = renderMenu(plain, { allowOutsideClick: true })

  fireEvent.click(trigger)
  fireEvent.click(screen.getByRole('button', { name: 'Pause' }))

  expect(screen.queryByRole('menu')).toBeNull()
  expect(onClick).toHaveBeenCalledTimes(1)
})

test('Tab from an open trigger closes the panel', () => {
  const { trigger } = renderMenu(plain)
  trigger.focus()
  fireEvent.click(trigger)
  expect(screen.getByRole('menu', { name: 'Panel' })).toBeInTheDocument()

  fireEvent.keyDown(trigger, { key: 'Tab' })
  expect(screen.queryByRole('menu')).toBeNull()
})

test('ArrowDown and ArrowUp open into the first and last item', () => {
  const { trigger } = renderMenu(plain)

  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(screen.getByRole('menuitem', { name: 'Rename' })).toHaveFocus()
  fireEvent.keyDown(trigger, { key: 'Escape' })

  fireEvent.keyDown(trigger, { key: 'ArrowUp' })
  expect(screen.getByRole('menuitem', { name: 'Remove' })).toHaveFocus()
})

test('arrow keys on an already-open trigger still enter the panel', () => {
  const { trigger } = renderMenu(plain)
  fireEvent.click(trigger)
  expect(screen.getByRole('menu', { name: 'Panel' })).toBeInTheDocument()

  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(screen.getByRole('menuitem', { name: 'Rename' })).toHaveFocus()

  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowUp' })
  expect(screen.getByRole('menuitem', { name: 'Remove' })).toHaveFocus()
})

test('ArrowUp with no focused item lands on the last item, not the second to last', () => {
  const { trigger } = renderMenu(plain)
  fireEvent.click(trigger)
  const panel = screen.getByRole('menu', { name: 'Panel' })

  fireEvent.keyDown(panel, { key: 'ArrowUp' })
  expect(screen.getByRole('menuitem', { name: 'Remove' })).toHaveFocus()
})

test('arrows cycle, Home and End jump, and Tab closes without stealing focus back', () => {
  const { trigger } = renderMenu(plain)
  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  const first = screen.getByRole('menuitem', { name: 'Rename' })
  const second = screen.getByRole('menuitem', { name: 'Duplicate' })
  const last = screen.getByRole('menuitem', { name: 'Remove' })

  fireEvent.keyDown(first, { key: 'ArrowDown' })
  expect(second).toHaveFocus()
  fireEvent.keyDown(second, { key: 'ArrowDown' })
  expect(last).toHaveFocus()
  fireEvent.keyDown(last, { key: 'ArrowDown' })
  expect(first).toHaveFocus()
  fireEvent.keyDown(first, { key: 'ArrowUp' })
  expect(last).toHaveFocus()
  fireEvent.keyDown(last, { key: 'End' })
  expect(last).toHaveFocus()
  fireEvent.keyDown(last, { key: 'Home' })
  expect(first).toHaveFocus()

  fireEvent.keyDown(first, { key: 'Tab' })
  expect(screen.queryByRole('menu')).toBeNull()
})

test('the trigger carries a tooltip, menu semantics and the open state', () => {
  const { trigger } = renderMenu(plain, { triggerTitle: 'Table settings' })

  expect(trigger).toHaveAttribute('title', 'Table settings')
  expect(trigger).toHaveClass('menu-trigger')
  expect(trigger).toHaveAttribute('aria-haspopup', 'menu')
  expect(trigger).toHaveAttribute('aria-expanded', 'false')

  fireEvent.click(trigger)
  expect(trigger).toHaveAttribute('aria-expanded', 'true')
  const panel = screen.getByRole('menu', { name: 'Panel' })
  expect(trigger).toHaveAttribute('aria-controls', panel.id)
})

test('the panel is drawn into the container when one is given, and into the body otherwise', () => {
  const host = document.createElement('div')
  document.body.appendChild(host)
  const { trigger } = renderMenu(plain, { container: { current: host } })
  fireEvent.click(trigger)
  expect(host.contains(screen.getByRole('menu'))).toBe(true)
  fireEvent.click(trigger)
  cleanup()
  host.remove()

  const { trigger: again } = renderMenu(plain, { container: { current: null } })
  fireEvent.click(again)
  expect(screen.getByRole('menu').parentElement).toBe(document.body)
})

test('a disabled trigger closes an open menu and cannot reopen it', () => {
  const menu = (disabled: boolean) => <Menu label="Languages" triggerClassName="trigger" disabled={disabled} items={[{ label: 'English', onSelect: vi.fn() }]}>Language</Menu>
  const view = render(menu(false))
  const trigger = screen.getByRole('button', { name: 'Language' })
  fireEvent.click(trigger)
  expect(screen.getByRole('menu')).toBeInTheDocument()
  view.rerender(menu(true))
  expect(trigger).toBeDisabled()
  expect(screen.queryByRole('menu')).not.toBeInTheDocument()
  fireEvent.click(trigger)
  expect(screen.queryByRole('menu')).not.toBeInTheDocument()
})

test('a keep-open entry leaves the menu open, and a disabled entry cannot be chosen', () => {
  const onSelect = vi.fn()
  const { trigger } = renderMenu([{ label: 'Sign out', key: 'sign-out', keepOpen: true, onSelect }])
  fireEvent.click(trigger)
  fireEvent.click(screen.getByRole('menuitem', { name: 'Sign out' }))
  expect(onSelect).toHaveBeenCalledOnce()
  expect(screen.getByRole('menu')).toBeTruthy()
  cleanup()
  const busy = vi.fn()
  const { trigger: again } = renderMenu([{ label: 'Signing out…', key: 'sign-out', disabled: true, onSelect: busy }])
  fireEvent.click(again)
  const item = screen.getByRole('menuitem', { name: 'Signing out…' })
  expect((item as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(item)
  expect(busy).not.toHaveBeenCalled()
})

test('a toggle entry in a menu of actions is a menuitemcheckbox with a check mark while on, and no wash', () => {
  const onSelect = vi.fn()
  const { trigger } = renderMenu([
    { label: 'Rename', onSelect: () => {} },
    { label: 'Download overview', toggle: true, checked: true, onSelect },
    { label: 'Show hidden', toggle: true, checked: false, onSelect: () => {} },
  ])
  fireEvent.click(trigger)
  expect(screen.getByRole('menuitem', { name: 'Rename' })).not.toHaveAttribute('aria-checked')
  const on = screen.getByRole('menuitemcheckbox', { name: 'Download overview' })
  expect(on).toHaveAttribute('aria-checked', 'true')
  expect(on).not.toHaveClass('selected')
  expect(on.querySelector('.menu-check')).toHaveAttribute('data-on')
  const off = screen.getByRole('menuitemcheckbox', { name: 'Show hidden' })
  expect(off).toHaveAttribute('aria-checked', 'false')
  expect(off.querySelector('.menu-check')).not.toHaveAttribute('data-on')
  fireEvent.click(on)
  expect(onSelect).toHaveBeenCalledTimes(1)
})

/** A menu whose host renders again with new props, and what `onOpenChange` was told (a new function on each render). */
function hosted(first: Partial<Parameters<typeof Menu>[0]> = {}) {
  const told: boolean[] = []
  const menu = (props: Partial<Parameters<typeof Menu>[0]>) => (
    <Menu label="Panel" triggerClassName="icon-btn" items={plain} onOpenChange={(open) => told.push(open)} {...props}>Open panel</Menu>
  )
  const view = render(menu(first))
  return { told, trigger: screen.getByRole('button', { name: 'Open panel' }), host: (props: Partial<Parameters<typeof Menu>[0]>) => view.rerender(menu(props)) }
}
const isOpen = () => screen.queryByRole('menu') !== null

test('onOpenChange is told once on mount and once per change, and not on a render of the host', () => {
  const { told, trigger, host } = hosted()
  expect(told).toEqual([false])
  host({})
  expect(told).toEqual([false])
  fireEvent.click(trigger)
  expect(told).toEqual([false, true])
  host({})
  expect(told).toEqual([false, true])
  fireEvent.click(screen.getByRole('menuitem', { name: 'Rename' }))
  expect(told).toEqual([false, true, false])
})

test('a menu closed by its host stays closed when the trigger is enabled again, and says so once', () => {
  const { told, trigger, host } = hosted()
  fireEvent.click(trigger)
  host({ disabled: true })
  expect(isOpen()).toBe(false)
  expect(trigger).toHaveAttribute('aria-expanded', 'false')
  host({ disabled: false })
  expect(isOpen()).toBe(false)
  expect(told).toEqual([false, true, false])
  fireEvent.click(trigger)
  expect(isOpen()).toBe(true)
})

test('a change of the navigation hint opens and closes the menu and leaves focus alone', () => {
  const { told, trigger, host } = hosted()
  host({ navigationHint: true })
  expect(isOpen()).toBe(true)
  expect(document.body).toHaveFocus()
  host({ navigationHint: false })
  expect(isOpen()).toBe(false)
  expect(told).toEqual([false, true, false])

  // Between two changes the menu is the person's.
  fireEvent.click(trigger)
  host({ navigationHint: false })
  expect(isOpen()).toBe(true)
  host({ navigationHint: true })
  fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' })
  expect(trigger).toHaveFocus()
  host({ navigationHint: true })
  expect(isOpen()).toBe(false)

  // No hint is no news.
  fireEvent.click(trigger)
  host({})
  expect(isOpen()).toBe(true)
  expect(told).toEqual([false, true, false, true, false, true])
})
