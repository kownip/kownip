import { afterEach, beforeEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { SettingsGeneral } from './SettingsGeneral'
import { PREFS_KEY, reloadPrefs } from '../prefs'

beforeEach(() => {
  localStorage.clear()
  reloadPrefs()
})

afterEach(cleanup)

test('the refresh interval is saved at once', () => {
  render(<SettingsGeneral />)
  const group = screen.getByRole('radiogroup', { name: 'Refresh interval' })
  fireEvent.click(within(group).getByRole('radio', { name: 'Off' }))
  expect(JSON.parse(localStorage.getItem(PREFS_KEY)!).refreshSeconds).toBe(0)
})
