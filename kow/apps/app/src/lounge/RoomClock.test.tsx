import { afterEach, beforeEach, expect, test } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { RoomClock, deltaText } from './RoomClock'
import { LoungeContext } from './useLounge'
import { makeLounge, makeRoom } from './testing'
import { reloadLoungePrefs, setLoungePrefs } from './prefs'

beforeEach(() => { localStorage.clear(); reloadLoungePrefs() })
afterEach(() => { cleanup() })

const mount = (place: 'player' | 'menu') => render(
  <LoungeContext.Provider value={makeLounge({ room: makeRoom(), syncSample: () => ({ roomMs: 61_000, localMs: 61_120 }) })}>
    <RoomClock place={place} />
  </LoungeContext.Provider>,
)

test('the gap reads + ahead, − behind, in ms below a second', () => {
  expect(deltaText(120)).toBe('+120 ms')
  expect(deltaText(-40)).toBe('−40 ms')
  expect(deltaText(0)).toBe('±0 ms')
  expect(deltaText(-1530)).toBe('−1.5 s')
})

test('off by default; shows the room time and the gap only in the place the device picked', () => {
  const { container } = mount('player')
  expect(container.textContent).toBe('')
  act(() => setLoungePrefs({ showRoomTime: true, showDelta: true }))
  expect(screen.getByText('Room 1:01')).toBeInTheDocument()
  expect(screen.getByText('+120 ms')).toBeInTheDocument()
  act(() => setLoungePrefs({ timePlace: 'menu' }))
  expect(container.textContent).toBe('')
})

test('the device settings stay in storage', () => {
  setLoungePrefs({ nudge: false, showDelta: true, timePlace: 'menu' })
  reloadLoungePrefs()
  expect(JSON.parse(localStorage.getItem('kownip.lounge.prefs')!)).toMatchObject({ nudge: false, showDelta: true, timePlace: 'menu' })
})
