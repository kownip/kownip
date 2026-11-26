import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { Drawer, sheetCloses, sheetTakesDrag } from './Drawer'

afterEach(cleanup)

test('a drag down closes the sheet past 30% of its height or on a fast flick, and springs back otherwise', () => {
  expect(sheetCloses(119, 400, 0)).toBe(false)
  expect(sheetCloses(120, 400, 0)).toBe(true)
  expect(sheetCloses(40, 400, 0.8)).toBe(true)
  expect(sheetCloses(6, 400, 2)).toBe(false)
  expect(sheetCloses(-200, 400, 2)).toBe(false)
})

test('the bottom sheet is a named dialog with a grab bar and a close button', () => {
  const onClose = vi.fn()
  render(<Drawer variant="bottom" title="Pilot" onClose={onClose}><p>Body</p></Drawer>)
  const dialog = screen.getByRole('dialog', { name: 'Pilot' })
  expect(dialog.querySelector('.drawer-bottom .drawer-grab')).not.toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect(onClose).toHaveBeenCalled()
})

test('the floating head has a grab pill too, and no header row', () => {
  render(<Drawer variant="bottom" head="float" title="Pilot" onClose={() => {}}><p>Body</p></Drawer>)
  const dialog = screen.getByRole('dialog', { name: 'Pilot' })
  expect(dialog.querySelector('.drawer-float > .drawer-grab')).not.toBeNull()
  expect(dialog.querySelector('.drawer-head--sheet')).toBeNull()
})

test('the body drags the sheet only downwards from its top; the grab bar always does', () => {
  expect(sheetTakesDrag(true, 300, -20)).toBe(true)
  expect(sheetTakesDrag(false, 0, 20)).toBe(true)
  expect(sheetTakesDrag(false, 0, -20)).toBe(false)
  expect(sheetTakesDrag(false, 40, 20)).toBe(false)
})

test('a touch drag past the threshold closes the sheet; a short one springs back', async () => {
  const onClose = vi.fn()
  render(<Drawer variant="bottom" title="Pilot" onClose={onClose}><p>Body</p></Drawer>)
  const panel = document.querySelector<HTMLElement>('.drawer-bottom')!
  Object.defineProperty(panel, 'offsetHeight', { value: 400 })
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }))) // reduced motion: closes at once
  const grab = panel.querySelector('.drawer-grab')!
  const drag = (to: number) => {
    fireEvent.touchStart(grab, { touches: [{ clientY: 100 }], timeStamp: 0 })
    fireEvent.touchMove(grab, { touches: [{ clientY: 100 + to / 2 }], timeStamp: 400 })
    fireEvent.touchMove(grab, { touches: [{ clientY: 100 + to }], timeStamp: 800 })
    fireEvent.touchEnd(grab, { changedTouches: [{ clientY: 100 + to }], timeStamp: 1000 })
  }
  drag(10) // too short for a flick or the threshold (jsdom gives the events no real time stamps)
  expect(onClose).not.toHaveBeenCalled()
  expect(panel.style.getPropertyValue('--sheet-drag')).toBe('')
  drag(200)
  expect(onClose).toHaveBeenCalled()
  vi.unstubAllGlobals()
})
