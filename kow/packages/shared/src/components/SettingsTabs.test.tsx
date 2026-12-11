import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { SettingsArea } from './Settings'
import { SettingsTabs, type SettingsTabItem } from './SettingsTabs'

const TWO: SettingsTabItem[] = [
  { id: 'layout', label: 'Layout', sub: [{ id: 'layout-home', label: 'Home' }, { id: 'layout-title', label: 'Title' }] },
  { id: 'theme', label: 'Theme' },
  { id: 'motion', label: 'Motion', sub: [{ id: 'motion-pages', label: 'Pages' }, { id: 'motion-player', label: 'Player' }] },
]
const ONE: SettingsTabItem[] = [{ id: 'log', label: 'Log' }, { id: 'files', label: 'Files' }]

/** A screen as wide as a phone (760px and below) or wider. */
const screenIs = (phone: boolean) =>
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width: 760px'), addEventListener: vi.fn(), removeEventListener: vi.fn() })))

/** jsdom has no layout: every tab is drawn 100px wide, one after the other in its list, and every element is on screen. */
const offsetLeft = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetLeft')!
const offsetWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth')!
beforeEach(() => {
  screenIs(false)
  const place = (el: HTMLElement) => (el.getAttribute('role') === 'tab' && el.parentElement ? Array.from(el.parentElement.querySelectorAll('[role="tab"]')).indexOf(el) : -1)
  Object.defineProperty(HTMLElement.prototype, 'offsetLeft', { configurable: true, get(this: HTMLElement) { return Math.max(place(this), 0) * 100 } })
  Object.defineProperty(HTMLElement.prototype, 'offsetWidth', { configurable: true, get(this: HTMLElement) { return place(this) >= 0 ? 100 : 0 } })
  vi.spyOn(Element.prototype, 'getClientRects').mockReturnValue([new DOMRect(0, 0, 100, 40)] as unknown as DOMRectList)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  Object.defineProperty(HTMLElement.prototype, 'offsetLeft', offsetLeft)
  Object.defineProperty(HTMLElement.prototype, 'offsetWidth', offsetWidth)
})

const body = (panel: string) => <button type="button">Control in {panel}</button>

test('wide, two levels: one strip; a tab with sub tabs opens their slider after a divider, and a sub tab choice names both', () => {
  const onChange = vi.fn()
  const { container, rerender } = render(<SettingsTabs label="Appearance areas" tabs={TWO} tab="theme" onChange={onChange}>{body}</SettingsTabs>)
  const strip = container.querySelector('.kow-set-tabstrip')!
  expect(strip).not.toHaveAttribute('data-open')
  expect(screen.getAllByRole('tablist')).toHaveLength(1)
  expect(screen.getByRole('tab', { name: 'Theme' })).toHaveAttribute('aria-selected', 'true')
  // A tab without sub tabs is its own panel: the page's body is drawn as it is.
  expect(screen.queryByRole('tabpanel')).toBeNull()

  rerender(<SettingsTabs label="Appearance areas" tabs={TWO} tab="layout" sub="layout-title" onChange={onChange}>{body}</SettingsTabs>)
  expect(strip).toHaveAttribute('data-open')
  expect(strip).toHaveAttribute('data-material', 'control')
  expect(strip.querySelector('.kow-set-tabstrip-div')).toBeTruthy()
  const pages = screen.getByRole('tablist', { name: 'Layout pages' })
  expect(strip).toContainElement(pages)
  expect(within(pages).getByRole('tab', { name: 'Title' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('tabpanel')).toHaveAttribute('id', 'tabpanel-layout')
  expect(screen.getByRole('button', { name: 'Control in layout-title' })).toBeTruthy()

  fireEvent.click(within(pages).getByRole('tab', { name: 'Home' }))
  expect(onChange).toHaveBeenLastCalledWith('layout', 'layout-home')
  fireEvent.click(screen.getByRole('tab', { name: 'Motion' }))
  expect(onChange).toHaveBeenLastCalledWith('motion')

  // Back on a tab with none, the slider stays drawn so it can slide shut, but it cannot be reached.
  rerender(<SettingsTabs label="Appearance areas" tabs={TWO} tab="theme" onChange={onChange}>{body}</SettingsTabs>)
  expect(strip).not.toHaveAttribute('data-open')
  expect(strip.querySelector('.kow-set-tabstrip-sub')).toHaveAttribute('inert')
  expect(strip.querySelector('.kow-set-tabstrip-sub [role="tablist"]')).toHaveAttribute('aria-label', 'Layout pages')
})

test('the arrows move the focus and do not choose; Enter (a click on the focused tab) chooses; the edges go on to the sub tabs and the side rail', () => {
  const onChange = vi.fn()
  render(
    <div className="app">
      <nav className="side-rail"><a href="#/preferences" data-to="/preferences" aria-current="page">Preferences</a></nav>
      <SettingsTabs label="Appearance areas" tabs={TWO} tab="motion" onChange={onChange}>{body}</SettingsTabs>
    </div>,
  )
  const layout = screen.getByRole('tab', { name: 'Layout' })
  layout.focus()
  fireEvent.keyDown(layout, { key: 'ArrowRight' })
  expect(screen.getByRole('tab', { name: 'Theme' })).toHaveFocus()
  fireEvent.keyDown(document.activeElement!, { key: 'End' })
  const motion = screen.getByRole('tab', { name: 'Motion' })
  expect(motion).toHaveFocus()
  fireEvent.keyDown(motion, { key: 'ArrowRight' })
  expect(screen.getByRole('tab', { name: 'Pages' })).toHaveFocus()
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
  expect(motion).toHaveFocus()
  expect(onChange).not.toHaveBeenCalled()

  fireEvent.keyDown(motion, { key: 'Home' })
  expect(layout).toHaveFocus()
  fireEvent.keyDown(layout, { key: 'ArrowLeft' })
  expect(screen.getByRole('link', { name: 'Preferences' })).toHaveFocus()
  expect(onChange).not.toHaveBeenCalled()

  fireEvent.click(layout)
  expect(onChange).toHaveBeenCalledExactlyOnceWith('layout')
})

test('Arrow Down goes from a tab into the open tab panel', () => {
  render(<SettingsTabs label="Appearance areas" tabs={TWO} tab="layout" onChange={() => {}}>{body}</SettingsTabs>)
  const tab = screen.getByRole('tab', { name: 'Home' })
  tab.focus()
  fireEvent.keyDown(tab, { key: 'ArrowDown' })
  expect(screen.getByRole('button', { name: 'Control in layout-home' })).toHaveFocus()
})

test('dragging across the tabs previews what is under the pointer; letting go chooses it', () => {
  const onChange = vi.fn()
  const onPreview = vi.fn()
  const panels: string[] = []
  render(<SettingsTabs label="Appearance areas" tabs={TWO} tab="layout" onChange={onChange} onPreview={onPreview}>{(panel) => { panels.push(panel); return body(panel) }}</SettingsTabs>)
  const main = screen.getByRole('tablist', { name: 'Appearance areas' })
  act(() => {
    fireEvent.pointerDown(screen.getByRole('tab', { name: 'Layout' }), { pointerId: 1, pointerType: 'mouse', button: 0, clientX: 50 })
    // Past the slop, over the middle of the second tab (100 to 200).
    fireEvent.pointerMove(main, { pointerId: 1, pointerType: 'mouse', clientX: 150 })
  })
  expect(onPreview).toHaveBeenLastCalledWith('theme', undefined)
  expect(screen.getByRole('button', { name: 'Control in theme' })).toBeTruthy()
  expect(onChange).not.toHaveBeenCalled()
  act(() => { fireEvent.pointerUp(main, { pointerId: 1, pointerType: 'mouse' }) })
  expect(onPreview).toHaveBeenLastCalledWith(undefined, undefined)
  expect(onChange).toHaveBeenCalledExactlyOnceWith('theme')

  // The sub tabs preview too, inside their main tab's panel.
  onPreview.mockClear()
  const pages = screen.getByRole('tablist', { name: 'Layout pages' })
  act(() => {
    fireEvent.pointerDown(within(pages).getByRole('tab', { name: 'Home' }), { pointerId: 2, pointerType: 'mouse', button: 0, clientX: 50 })
    fireEvent.pointerMove(pages, { pointerId: 2, pointerType: 'mouse', clientX: 150 })
  })
  expect(onPreview).toHaveBeenLastCalledWith('layout', 'layout-title')
  expect(screen.getByRole('tabpanel')).toHaveAttribute('id', 'tabpanel-layout')
  expect(panels.at(-1)).toBe('layout-title')
  act(() => { fireEvent.pointerUp(pages, { pointerId: 2, pointerType: 'mouse' }) })
  expect(onChange).toHaveBeenLastCalledWith('layout', 'layout-title')
})

test('phone, two levels: the main tabs share the width and the open tab sub tabs are a row of chips under them', () => {
  screenIs(true)
  const onChange = vi.fn()
  // As the pages do: the body is a SettingsArea, the sub tab's panel inside its main tab's.
  const { container } = render(
    <SettingsTabs label="Appearance areas" tabs={TWO} tab="layout" sub="layout-title" onChange={onChange}>
      {(panel) => <SettingsArea area={panel} tab={panel}>{body}</SettingsArea>}
    </SettingsTabs>,
  )
  const bar = container.querySelector('.kow-set-tabbar')!
  expect(bar).toHaveAttribute('data-levels', '2')
  expect(bar).toHaveAttribute('data-phone')
  const main = screen.getByRole('tablist', { name: 'Appearance areas' })
  expect(main.closest('.kow-tabs')).toBeTruthy()
  expect(main).not.toHaveClass('kow-chips')
  expect(container.querySelector('.kow-set-tabstrip')).toBeNull()
  const chips = screen.getByRole('tablist', { name: 'Layout pages' })
  expect(chips).toHaveClass('kow-chips')
  expect(chips.closest('.kow-chips-bar')).toBeTruthy()
  expect(within(chips).getByRole('tab', { name: 'Title' })).toHaveAttribute('aria-selected', 'true')

  fireEvent.click(within(chips).getByRole('tab', { name: 'Home' }))
  expect(onChange).toHaveBeenLastCalledWith('layout', 'layout-home')

  // Each chosen tab controls a panel that is there, and no id is used twice.
  const controlled = screen.getAllByRole('tab', { selected: true }).map((tab) => tab.getAttribute('aria-controls'))
  expect(controlled).toEqual(['tabpanel-layout', 'tabpanel-layout-title'])
  for (const id of controlled) expect(document.getElementById(id!)).toHaveAttribute('role', 'tabpanel')
  const ids = Array.from(document.querySelectorAll('[id]'), (el) => el.id)
  expect(new Set(ids).size).toBe(ids.length)
})

test('phone, two levels: a tab without sub tabs gets no row of chips', () => {
  screenIs(true)
  const { container } = render(<SettingsTabs label="Appearance areas" tabs={TWO} tab="theme" onChange={() => {}}>{body}</SettingsTabs>)
  expect(screen.getAllByRole('tablist')).toHaveLength(1)
  expect(container.querySelector('.kow-chips')).toBeNull()
  expect(screen.getByRole('tab', { name: 'Theme' })).toHaveAttribute('aria-selected', 'true')
})

test('phone, one level: the tabs are a row of chips', () => {
  screenIs(true)
  const onChange = vi.fn()
  const { container } = render(<SettingsTabs label="Log views" tabs={ONE} tab="log" onChange={onChange} end={<button type="button">Reset all</button>} />)
  expect(container.querySelector('.kow-set-tabbar')).toHaveAttribute('data-levels', '1')
  const list = screen.getByRole('tablist', { name: 'Log views' })
  expect(list).toHaveClass('kow-chips')
  fireEvent.click(within(list).getByRole('tab', { name: 'Files' }))
  expect(onChange).toHaveBeenCalledExactlyOnceWith('files')
  expect(container.querySelector('.kow-set-tabbar-end')).toContainElement(screen.getByRole('button', { name: 'Reset all' }))
})

test('wide, one level: plain tabs, and the page own button at the end of the bar', () => {
  const { container } = render(<SettingsTabs label="Log views" tabs={ONE} tab="files" onChange={() => {}} end={<button type="button">Reset all</button>} />)
  const list = screen.getByRole('tablist', { name: 'Log views' })
  expect(list).not.toHaveClass('kow-chips')
  expect(container.querySelector('.kow-set-tabstrip')).toBeNull()
  expect(screen.getByRole('tab', { name: 'Files' })).toHaveAttribute('aria-selected', 'true')
  expect(container.querySelector('.kow-set-tabbar-end')).toContainElement(screen.getByRole('button', { name: 'Reset all' }))
})
