import { expect, test } from 'vitest'
import { demoEpisodes, demoProgress, demoSeriesProgress, demoTitle, isDemo } from './demo'

test('Home mock ids open as demo titles, and other ids do not', () => {
  expect(isDemo('t1')).toBe(true)
  expect(isDemo('t1-s2-e4')).toBe(true)
  expect(isDemo('3f9c1c2e-aaaa')).toBe(false)
  expect(demoTitle('t1')?.kind).toBe('series')
  expect(demoTitle('t2')?.kind).toBe('movie')
  expect(demoTitle('nope')).toBeUndefined()
})

test('a series watched to S2 E4 has earlier episodes watched, that one part way, later ones untouched', () => {
  expect(demoProgress('t1-s1-e9')?.watched).toBe(true)
  expect(demoProgress('t1-s2-e3')?.watched).toBe(true)
  const here = demoProgress('t1-s2-e4')
  expect(here?.watched).toBe(false)
  expect(here?.position_ms).toBeGreaterThan(0)
  expect(demoProgress('t1-s2-e5')).toBeNull()
  expect(demoEpisodes('t1-s2')).toHaveLength(10)
})

test('series progress includes watched and partial episodes but omits untouched ones', () => {
  const items = demoSeriesProgress('t1').items
  expect(items.find((item) => item.episode_id === 't1-s1-e9')?.watched).toBe(true)
  const partial = items.find((item) => item.episode_id === 't1-s2-e4')
  expect(partial?.position_ms).toBeGreaterThan(0)
  expect(partial?.watched).toBe(false)
  expect(items.some((item) => item.episode_id === 't1-s2-e5')).toBe(false)
})
