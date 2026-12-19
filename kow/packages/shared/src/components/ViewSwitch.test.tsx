import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { ViewSwitch } from './ViewSwitch'

beforeEach(() => { vi.useFakeTimers() })
afterEach(() => { cleanup(); vi.useRealTimers() })

const radio = (name: string) => screen.getByRole<HTMLInputElement>('radio', { name })

test('shows the choice at once and reports it after a frame', () => {
  const onChange = vi.fn()
  render(<ViewSwitch label="View" views={['list', 'table']} value="list" onChange={onChange} />)
  fireEvent.click(radio('Table'))
  expect(radio('Table').checked).toBe(true)
  expect(onChange).not.toHaveBeenCalled()
  act(() => { vi.runAllTimers() })
  expect(onChange.mock.calls).toEqual([['table']])
})

test('a second tap before the frame reports only the last choice', () => {
  const onChange = vi.fn()
  render(<ViewSwitch label="View" views={['list', 'cards', 'table']} value="list" onChange={onChange} />)
  fireEvent.click(radio('Table'))
  fireEvent.click(radio('Cards'))
  act(() => { vi.runAllTimers() })
  expect(onChange.mock.calls).toEqual([['cards']])
})

test('the choice is reported also when the switch is gone by then', () => {
  const onChange = vi.fn()
  const { unmount } = render(<ViewSwitch label="View" views={['list', 'table']} value="list" onChange={onChange} />)
  fireEvent.click(radio('Table'))
  unmount()
  vi.runAllTimers()
  expect(onChange.mock.calls).toEqual([['table']])
})
