import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ApiError } from '@kow/shared'
import { ScheduleInput } from './ScheduleInput'
import * as settings from '../api/queries/settings'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

const ok = (schedule: string, kind: 'interval' | 'cron' = 'cron') => ({
  schedule, kind, time_zone: 'Europe/Berlin', next_runs: ['2026-11-21T03:00:00Z'],
})

test('custom cron that moss refuses shows its message and reports invalid', async () => {
  vi.spyOn(settings, 'checkSchedule').mockRejectedValue(new ApiError(400, 'invalid_schedule', 'Cron needs 5 fields.'))
  const onChange = vi.fn()
  render(<ScheduleInput value="* * *" label="Scan schedule" onChange={onChange} />)
  expect(await screen.findByRole('alert')).toHaveTextContent('Cron needs 5 fields.')
  expect(onChange).toHaveBeenLastCalledWith('* * *', false)
  expect(screen.getByLabelText('Scan schedule text')).toHaveAttribute('aria-invalid', 'true')
})

test('a valid cron lists the next run with the time zone', async () => {
  vi.spyOn(settings, 'checkSchedule').mockResolvedValue(ok('0 3 * * 1'))
  const onChange = vi.fn()
  render(<ScheduleInput value="0 3 * * 1" label="Scan schedule" onChange={onChange} />)
  await waitFor(() => expect(screen.getByText(/Europe\/Berlin/)).toBeInTheDocument())
  expect(onChange).toHaveBeenLastCalledWith('0 3 * * 1', true)
})

test('editing custom text checks the new text', async () => {
  const check = vi.spyOn(settings, 'checkSchedule').mockResolvedValue(ok('6h', 'interval'))
  render(<ScheduleInput value="2h" label="Scan schedule" onChange={() => {}} />)
  await waitFor(() => expect(check).toHaveBeenCalledWith('2h', false))
  const field = screen.getByLabelText('Scan schedule text')
  fireEvent.change(field, { target: { value: '6h' } })
  await waitFor(() => expect(check).toHaveBeenCalledWith('6h', false))
})

test('a parent render does not check the text again', async () => {
  const check = vi.spyOn(settings, 'checkSchedule').mockResolvedValue(ok('2h', 'interval'))
  const input = () => <ScheduleInput value="2h" label="Scan schedule" onChange={() => {}} />
  const view = render(input())
  await waitFor(() => expect(check).toHaveBeenCalledTimes(1))
  view.rerender(input())
  await new Promise((r) => setTimeout(r, 500)) // longer than the typing pause
  expect(check).toHaveBeenCalledTimes(1)
})

test('the answer goes to the handler of the last render', async () => {
  let answer: (result: ReturnType<typeof ok>) => void = () => {}
  const check = vi.spyOn(settings, 'checkSchedule').mockReturnValue(new Promise((resolve) => { answer = resolve }))
  const first = vi.fn()
  const last = vi.fn()
  const view = render(<ScheduleInput value="2h" label="Scan schedule" onChange={first} />)
  await waitFor(() => expect(check).toHaveBeenCalledTimes(1))
  view.rerender(<ScheduleInput value="2h" label="Scan schedule" onChange={last} />)
  answer(ok('2h', 'interval'))
  await waitFor(() => expect(last).toHaveBeenCalledExactlyOnceWith('2h', true))
  expect(first).not.toHaveBeenCalled()
})
