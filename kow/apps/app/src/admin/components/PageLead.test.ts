import { expect, test } from 'vitest'
import { PAGE_LEADS, ROUTE_LEADS } from './PageLead'
import { NAV_GROUPS, SECTION_PAGES } from './navItems'

test('every page description has a phone summary of one short sentence', () => {
  for (const [id, lead] of Object.entries(PAGE_LEADS)) {
    expect(lead.description.length, id).toBeGreaterThan(0)
    expect(lead.summary.length, `${id}: at most 80 characters`).toBeLessThanOrEqual(80)
    expect(lead.summary.match(/[.!?]/g), `${id}: one sentence`).toHaveLength(1)
    expect(lead.summary.endsWith('.'), id).toBe(true)
  }
})

test('every page of the admin nav and every section page has a lead, so no phone title stands alone', () => {
  const routes = [...NAV_GROUPS.flat().map((item) => item.to), ...Object.values(SECTION_PAGES).flat().map((p) => p.to)]
  for (const route of routes) {
    const id = ROUTE_LEADS[route]
    expect(id, `${route} has a lead`).toBeDefined()
    expect(PAGE_LEADS[id!], route).toBeDefined()
  }
})
