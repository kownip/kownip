import { describe, expect, it } from 'vitest'
import { agoText, countText, scopeGroups, type Library, type Server } from './model'

const lib = (id: string, name: string, kind: Library['kind'] = 'movies', n = 3): Library =>
  ({ id, name, kind, counts: kind === 'movies' ? { movies: n } : { series: n } }) as Library
const server: Server = { id: 'local', name: 'Studio', host: 'x', online: true }

describe('scopeGroups', () => {
  const libs = [lib('b', 'Zed'), lib('a', 'Alpha')]
  it('groups all libraries by server', () => {
    const r = scopeGroups('all', [server], libs, [])
    expect(r.groups).toHaveLength(1)
    expect(r.groups[0]!.server).toBe(server)
    expect(r.groups[0]!.libs.map((l) => l.name)).toEqual(['Alpha', 'Zed'])
  })
  it('lists pinned libraries flat', () => {
    const r = scopeGroups('pinned', [server], libs, ['b'])
    expect(r.title).toBe('Pinned')
    expect(r.groups).toEqual([{ libs: [libs[0]] }])
  })
  it('lists one server flat under its name', () => {
    const r = scopeGroups('local', [server], libs, [])
    expect(r.title).toBe('Studio')
    expect(r.groups[0]!.server).toBeUndefined()
  })
})

describe('countText', () => {
  it('says movies and series with a plural', () => {
    expect(countText(lib('a', 'A', 'movies', 1))).toBe('1 movie')
    expect(countText(lib('a', 'A', 'movies', 1200))).toBe('1,200 movies')
    expect(countText(lib('a', 'A', 'shows', 4))).toBe('4 series')
  })
})

describe('agoText', () => {
  const now = Date.parse('2026-11-13T12:00:00Z')
  it('is nothing without a date, and "just now" inside a minute', () => {
    expect(agoText(undefined, now)).toBeUndefined()
    expect(agoText('2026-11-13T11:59:30Z', now)).toBe('just now')
  })
  it('counts hours and days back', () => {
    expect(agoText('2026-11-13T10:00:00Z', now)).toBe('2 hours ago')
    expect(agoText('2026-11-11T12:00:00Z', now)).toBe('2 days ago')
  })
})
