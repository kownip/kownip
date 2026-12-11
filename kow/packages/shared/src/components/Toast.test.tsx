import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { Toast } from './Toast'

afterEach(() => { cleanup(); document.querySelectorAll('dialog').forEach((d) => d.remove()) })

test('a toast inside a dialog moves to the page when the dialog closes', () => {
  const sheet = document.createElement('dialog')
  sheet.setAttribute('open', '')
  const matches = sheet.matches.bind(sheet)
  vi.spyOn(sheet, 'matches').mockImplementation((selector: string) => selector === ':modal' || matches(selector))
  document.body.append(sheet)
  const { container } = render(<Toast message="Added 2 libraries." />)
  expect(sheet.contains(screen.getByRole('status'))).toBe(true)
  act(() => {
    sheet.removeAttribute('open')
    sheet.remove()
    sheet.dispatchEvent(new Event('close'))
  })
  expect(container.contains(screen.getByRole('status'))).toBe(true)
})
