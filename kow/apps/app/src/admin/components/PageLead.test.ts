import { expect, test } from 'vitest'
import { MAX_LEAD, PAGE_LEADS } from './PageLead'

test('every page description fits in two lines', () => {
  const long = Object.entries(PAGE_LEADS).filter(([, lead]) => lead.description.length > MAX_LEAD).map(([id]) => id)
  expect(long).toEqual([])
})
