import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { Toast } from './Toast'

afterEach(() => { cleanup(); document.querySelectorAll('dialog').forEach((d) => d.remove()) })

test('a toast shown while a modal dialog is open goes inside it, above the covered page', () => {
  const sheet = document.createElement('dialog')
  sheet.setAttribute('open', '')
  // jsdom has no showModal, so the dialog says it is modal itself.
  const matches = sheet.matches.bind(sheet)
  vi.spyOn(sheet, 'matches').mockImplementation((selector: string) => selector === ':modal' || matches(selector))
  document.body.append(sheet)
  render(<Toast message="Searching for S1 E4…" />)
  expect(sheet.contains(screen.getByRole('status'))).toBe(true)
})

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

test('a dialog that is open but not modal does not take the toast', () => {
  const panel = document.createElement('dialog')
  panel.setAttribute('open', '')
  document.body.append(panel)
  const { container } = render(<Toast message="Grabbed it" />)
  expect(container.contains(screen.getByRole('status'))).toBe(true)
})

test('a toast with no dialog open stays in the page', () => {
  const { container } = render(<Toast message="Grabbed it" />)
  expect(container.contains(screen.getByRole('status'))).toBe(true)
})
