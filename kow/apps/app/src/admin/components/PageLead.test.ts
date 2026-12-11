import { expect, test } from 'vitest'
import { PAGE_LEADS } from './PageLead'

test('every page description has a phone summary of one short sentence', () => {
  for (const [id, lead] of Object.entries(PAGE_LEADS)) {
    expect(lead.description.length, id).toBeGreaterThan(0)
    expect(lead.summary.length, `${id}: at most 80 characters`).toBeLessThanOrEqual(80)
    expect(lead.summary.match(/[.!?]/g), `${id}: one sentence`).toHaveLength(1)
    expect(lead.summary.endsWith('.'), id).toBe(true)
  }
})
