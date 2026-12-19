import { expect, test } from 'vitest'
import { plainReason } from './otherAppsModel'

test('a refusal names a setting by its label, never by its key', () => {
  expect(plainReason('KOWNIP_ACQUISITION_RSS_INTERVAL_MINUTES must be 0 (off) or at least 10'))
    .toBe('RSS Sync Interval (minutes) must be 0 (off) or at least 10.')
})
