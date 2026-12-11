import { afterEach, beforeEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { SettingsGeneral } from './SettingsGeneral'
import { ADMIN_KEYS } from '../storageKeys'

beforeEach(() => {
  localStorage.clear()
})

afterEach(cleanup)

test('the refresh interval is saved at once', () => {
  render(<SettingsGeneral />)
  const group = screen.getByRole('radiogroup', { name: 'Refresh interval' })
  fireEvent.click(within(group).getByRole('radio', { name: 'Off' }))
  expect(JSON.parse(localStorage.getItem(ADMIN_KEYS.prefs)!).refreshSeconds).toBe(0)
})
