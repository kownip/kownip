import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { AuthProvider } from '@kow/shared'
import { FOLD_DELAY_MS, TitleActions, type TitleAction } from './TitleActions'

const admin = { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: true }
const viewer = { id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false }

let me: unknown = admin
beforeEach(() => {
  me = admin
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(me), { status: 200 })))
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  delete document.documentElement.dataset.inputMode
})

function mount(props: { kind?: 'movie' | 'series'; mode?: 'hero' | 'compact'; onAction?: (a: TitleAction) => void; onSearchMonitored?: () => void } = {}) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AuthProvider>
        <button type="button">Outside</button>
        <TitleActions kind={props.kind ?? 'series'} mode={props.mode ?? 'hero'} onAction={props.onAction} onSearchMonitored={props.onSearchMonitored} />
      </AuthProvider>
    </QueryClientProvider>,
  )
}

/** The nine-dot button, once the session has loaded. */
const trigger = () => screen.findByRole('button', { name: 'Title actions' })
const row = () => screen.getByRole('toolbar', { name: 'Title actions' })
const isOpen = () => row().hasAttribute('data-open') && !row().hasAttribute('inert')
const labels = () => [...row().querySelectorAll('button')].map((b) => b.textContent)

test('a viewer who is not an administrator sees no nine-dot button', async () => {
  me = viewer
  mount()
  await act(async () => {})
  expect(screen.queryByRole('button', { name: 'Title actions' })).toBeNull()
  expect(screen.queryByRole('toolbar')).toBeNull()
})

test('the labels follow the kind: a series manages episodes, a film manages files', async () => {
  mount({ kind: 'series' })
  await trigger()
  expect(labels()).toEqual(['Search Monitored', 'Manage Episodes', 'History', 'Series Monitoring', 'Edit', 'Delete'])
  cleanup()
  mount({ kind: 'movie' })
  await trigger()
  expect(labels()).toEqual(['Search Movie', 'Manage Files', 'History', 'Monitoring', 'Edit', 'Delete'])
})

test('full hero: a click unfolds the row and a second click folds it; folded actions are inert', async () => {
  mount()
  const button = await trigger()
  expect(button).toHaveAttribute('aria-expanded', 'false')
  expect(button).toHaveAttribute('aria-controls', row().id)
  expect(row()).toHaveAttribute('inert')
  fireEvent.click(button, { detail: 1 })
  expect(isOpen()).toBe(true)
  expect(button).toHaveAttribute('aria-expanded', 'true')
  fireEvent.click(button, { detail: 1 })
  expect(isOpen()).toBe(false)
})

test('the actions unfold nearest first and fold farthest first: --ta-i counts from the button', async () => {
  mount()
  await trigger()
  const order = [...row().children].map((el) => (el as HTMLElement).style.getPropertyValue('--ta-i'))
  // Search, a divider, Manage, History, a divider, Monitoring, Edit, Delete.
  expect(order).toEqual(['5', '4', '4', '3', '2', '2', '1', '0'])
})

test('Escape folds the row and returns focus to the nine-dot button', async () => {
  mount()
  const button = await trigger()
  fireEvent.click(button) // a keyboard click (detail 0): unfolds and focuses the first action
  expect(isOpen()).toBe(true)
  expect(screen.getByRole('button', { name: 'Search Monitored' })).toHaveFocus()
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
  expect(isOpen()).toBe(false)
  expect(button).toHaveFocus()
})

test('a press outside folds the row', async () => {
  mount()
  const button = await trigger()
  fireEvent.click(button, { detail: 1 })
  fireEvent.pointerDown(screen.getByRole('button', { name: 'Edit' }))
  expect(isOpen()).toBe(true)
  fireEvent.pointerDown(screen.getByRole('button', { name: 'Outside' }))
  expect(isOpen()).toBe(false)
})

test('arrow keys move through the actions in screen order, then to the nine-dot button', async () => {
  mount()
  const button = await trigger()
  fireEvent.keyDown(button, { key: 'ArrowLeft' })
  const focused = () => document.activeElement?.textContent || document.activeElement?.getAttribute('aria-label')
  expect(isOpen()).toBe(true)
  expect(focused()).toBe('Delete')
  const seen = [focused()]
  for (let i = 0; i < 6; i++) {
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
    seen.push(focused())
  }
  expect(seen).toEqual(['Delete', 'Edit', 'Series Monitoring', 'History', 'Manage Episodes', 'Search Monitored', 'Search Monitored'])
  fireEvent.keyDown(document.activeElement!, { key: 'End' })
  expect(focused()).toBe('Delete')
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
  expect(button).toHaveFocus()
  // One tab stop: only the last focused action is in the tab order.
  expect([...row().querySelectorAll('button')].map((b) => b.tabIndex)).toEqual([-1, -1, -1, -1, -1, 0])
})

test('an action folds the row and goes to its handler', async () => {
  const onAction = vi.fn()
  mount({ onAction })
  fireEvent.click(await trigger(), { detail: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Edit' }))
  expect(onAction).toHaveBeenCalledWith('edit')
  expect(isOpen()).toBe(false)
})

test('without a handler an action opens a placeholder dialog', async () => {
  mount({ kind: 'movie' })
  fireEvent.click(await trigger(), { detail: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Manage Files' }))
  const dialog = screen.getByRole('alertdialog', { name: 'Manage Files' })
  expect(dialog).toHaveTextContent('Coming soon.')
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
})

test('Search Monitored asks first; Search calls the handler, Cancel does not', async () => {
  const onSearchMonitored = vi.fn()
  const onAction = vi.fn()
  mount({ onSearchMonitored, onAction })
  fireEvent.click(await trigger(), { detail: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Search Monitored' }))
  expect(isOpen()).toBe(false)
  expect(screen.getByRole('alertdialog', { name: 'Search Monitored' })).toHaveTextContent('Search for all the episodes that are monitored?')
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(onSearchMonitored).not.toHaveBeenCalled()
  fireEvent.click(await trigger(), { detail: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Search Monitored' }))
  fireEvent.click(screen.getByRole('button', { name: 'Search' }))
  expect(onSearchMonitored).toHaveBeenCalledTimes(1)
  expect(onAction).not.toHaveBeenCalled()
  expect(screen.queryByRole('alertdialog')).toBeNull()
})

test('a film asks "Search for this movie?"', async () => {
  mount({ kind: 'movie' })
  fireEvent.click(await trigger(), { detail: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Search Movie' }))
  expect(screen.getByRole('alertdialog', { name: 'Search Movie' })).toHaveTextContent('Search for this movie?')
})

test('collapsed header: hover unfolds, leaving folds after the delay, and coming back cancels it', async () => {
  mount({ mode: 'compact' })
  const button = await trigger()
  vi.useFakeTimers()
  const area = button.parentElement!
  fireEvent.pointerEnter(area, { pointerType: 'mouse' })
  expect(isOpen()).toBe(true)
  fireEvent.pointerLeave(area, { pointerType: 'mouse' })
  act(() => { vi.advanceTimersByTime(FOLD_DELAY_MS - 50) })
  expect(isOpen()).toBe(true)
  fireEvent.pointerEnter(area, { pointerType: 'mouse' })
  act(() => { vi.advanceTimersByTime(FOLD_DELAY_MS * 2) })
  expect(isOpen()).toBe(true)
  fireEvent.pointerLeave(area, { pointerType: 'mouse' })
  act(() => { vi.advanceTimersByTime(FOLD_DELAY_MS) })
  expect(isOpen()).toBe(false)
})

test('collapsed header: a mouse click keeps the hover row open, a tap toggles it', async () => {
  mount({ mode: 'compact' })
  const button = await trigger()
  fireEvent.pointerEnter(button.parentElement!, { pointerType: 'mouse' })
  fireEvent.pointerDown(button, { pointerType: 'mouse' })
  fireEvent.click(button, { detail: 1 })
  expect(isOpen()).toBe(true)
  fireEvent.keyDown(document, { key: 'Escape' })
  expect(isOpen()).toBe(false)
  fireEvent.pointerDown(button, { pointerType: 'touch' })
  fireEvent.click(button, { detail: 1 })
  expect(isOpen()).toBe(true)
  fireEvent.pointerDown(button, { pointerType: 'touch' })
  fireEvent.click(button, { detail: 1 })
  expect(isOpen()).toBe(false)
})

test('collapsed header: keyboard focus unfolds the row, and Tab out folds it', async () => {
  mount({ mode: 'compact' })
  const button = await trigger()
  document.documentElement.dataset.inputMode = 'keyboard'
  act(() => button.focus())
  expect(isOpen()).toBe(true)
  fireEvent.blur(button, { relatedTarget: screen.getByRole('button', { name: 'Outside' }) })
  expect(isOpen()).toBe(false)
})
