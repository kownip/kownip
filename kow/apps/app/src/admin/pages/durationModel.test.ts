import { describe, expect, it } from 'vitest'
import { durationSeconds, joinDuration, splitDuration } from './durationModel'

describe('durations', () => {
  it('reads a moss duration', () => {
    expect(durationSeconds('6h0m0s')).toBe(21600)
    expect(durationSeconds('90m')).toBe(5400)
    expect(durationSeconds('1h30m')).toBe(5400)
    expect(durationSeconds('soon')).toBeUndefined()
    expect(durationSeconds('')).toBeUndefined()
  })
  it('picks the largest even unit', () => {
    expect(splitDuration(86400)).toEqual({ amount: 1, unit: 'days' })
    expect(splitDuration(5400)).toEqual({ amount: 90, unit: 'minutes' })
    expect(splitDuration(7200)).toEqual({ amount: 2, unit: 'hours' })
    expect(splitDuration(45)).toEqual({ amount: 45, unit: 'seconds' })
  })
  it('writes a duration moss reads', () => {
    expect(joinDuration(2, 'days')).toBe('48h')
    expect(joinDuration(90, 'minutes')).toBe('90m')
  })
})
