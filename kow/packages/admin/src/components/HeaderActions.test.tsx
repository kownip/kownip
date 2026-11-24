import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { AddIcon, RefreshIcon, SlidersIcon, TrashIcon, PencilIcon } from '@kow/shared'
import { HeaderActions, type HeaderAction } from './HeaderActions'

afterEach(cleanup)

const make = (n: number): HeaderAction[] => [
  { label: 'Add', icon: <AddIcon />, onSelect: vi.fn() },
  { label: 'Refresh', icon: <RefreshIcon />, onSelect: vi.fn() },
  { label: 'Rename', icon: <PencilIcon />, onSelect: vi.fn() },
  { label: 'Remove', icon: <TrashIcon />, onSelect: vi.fn() },
].slice(0, n)

const gear = <button type="button" aria-label="Settings"><SlidersIcon /></button>

test('three actions or fewer are all icon buttons, then the settings button', () => {
  const { container } = render(<HeaderActions actions={make(3)} settings={gear} />)
  const names = Array.from(container.querySelectorAll('.header-actions > button, .header-actions > .menu-wrap > button')).map((b) => b.getAttribute('aria-label'))
  expect(names).toEqual(['Add', 'Refresh', 'Rename', 'Settings'])
  expect(screen.queryByRole('button', { name: 'More actions' })).toBeNull()
})

test('more than three: the two most used stay as icons, the rest are in the menu, the settings button is last', () => {
  const actions = make(4)
  const { container } = render(<HeaderActions actions={actions} settings={gear} />)
  const row = container.querySelector('.header-actions')!
  const names = Array.from(row.querySelectorAll(':scope > button, :scope > .menu-wrap > button')).map((b) => b.getAttribute('aria-label'))
  expect(names).toEqual(['Add', 'Refresh', 'More actions', 'Settings'])
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }))
  const menu = screen.getByRole('menu', { name: 'More actions' })
  expect(within(menu).getAllByRole('menuitem').map((m) => m.textContent)).toEqual(['Rename', 'Remove'])
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Remove' }))
  expect(actions[3]!.onSelect).toHaveBeenCalled()
})
