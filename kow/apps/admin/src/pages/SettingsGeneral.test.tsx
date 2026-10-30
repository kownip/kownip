import { afterEach, beforeEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { SettingsGeneral } from './SettingsGeneral'
import { PREFS_KEY, reloadPrefs } from '../prefs'

beforeEach(() => {
  localStorage.clear()
  reloadPrefs()
})

afterEach(cleanup)

test('Theme shows Glass selected and two disabled options with a hint', () => {
  render(<SettingsGeneral />)
  expect((screen.getByRole('radio', { name: /Glass/ }) as HTMLInputElement).checked).toBe(true)
  expect(screen.getByRole('radio', { name: /Flat black/ })).toBeDisabled()
  expect(screen.getByRole('radio', { name: /Original/ })).toBeDisabled()
  expect(screen.getAllByText('Coming soon')).toHaveLength(2)
})

test('choosing reduce transparency On sets the attribute on <html>', () => {
  render(<SettingsGeneral />)
  fireEvent.click(screen.getByRole('radio', { name: 'On' }))
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('on')
  fireEvent.click(screen.getByRole('radio', { name: 'Follow system' }))
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBeNull()
  expect(JSON.parse(localStorage.getItem(PREFS_KEY)!).reduceTransparency).toBe('system')
})

test('the refresh interval is saved at once', () => {
  render(<SettingsGeneral />)
  const group = screen.getByRole('radiogroup', { name: 'Refresh interval' })
  fireEvent.click(within(group).getByRole('radio', { name: 'Off' }))
  expect(JSON.parse(localStorage.getItem(PREFS_KEY)!).refreshSeconds).toBe(0)
})

test('the two groups are headed Appearance and Refresh', () => {
  render(<SettingsGeneral />)
  expect(screen.getByRole('heading', { name: 'Appearance' })).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Refresh' })).toBeTruthy()
})
