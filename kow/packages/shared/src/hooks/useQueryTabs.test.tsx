import { afterEach, expect, test } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import type { ReactNode } from 'react'
import { MemoryRouter, useLocation, useNavigationType } from 'react-router'
import { useQueryTabs } from './useQueryTabs'

afterEach(cleanup)

const at = (url: string) => ({ children }: { children: ReactNode }) => <MemoryRouter initialEntries={['/home', url]} initialIndex={1}>{children}</MemoryRouter>
const hook = (tabKey: string, subKey?: string) => () => ({ tabs: useQueryTabs(tabKey, subKey), location: useLocation(), how: useNavigationType() })

test('the open tab and sub tab are read from the address; nothing there reads as null', () => {
  const { result } = renderHook(hook('tab', 'sub'), { wrapper: at('/preferences/appearance?tab=layout&sub=layout-home') })
  expect(result.current.tabs.tab).toBe('layout')
  expect(result.current.tabs.sub).toBe('layout-home')
  const bare = renderHook(hook('tab', 'sub'), { wrapper: at('/preferences/appearance') })
  expect(bare.result.current.tabs.tab).toBeNull()
  expect(bare.result.current.tabs.sub).toBeNull()
})

test('choosing a sub tab writes both, in place of the current entry, and keeps the other parameters', () => {
  const { result } = renderHook(hook('tab', 'sub'), { wrapper: at('/preferences/appearance?q=dark&tab=theme') })
  act(() => result.current.tabs.onChange('layout', 'layout-title'))
  const params = new URLSearchParams(result.current.location.search)
  expect(params.get('tab')).toBe('layout')
  expect(params.get('sub')).toBe('layout-title')
  expect(params.get('q')).toBe('dark')
  expect(result.current.location.pathname).toBe('/preferences/appearance')
  expect(result.current.how).toBe('REPLACE')
})

test('choosing a main tab drops the sub tab, so that tab opens on its first one', () => {
  const { result } = renderHook(hook('tab', 'sub'), { wrapper: at('/preferences/appearance?tab=layout&sub=layout-title') })
  act(() => result.current.tabs.onChange('motion'))
  expect(result.current.tabs.tab).toBe('motion')
  expect(result.current.tabs.sub).toBeNull()
  expect(result.current.location.search).toBe('?tab=motion')
  expect(result.current.how).toBe('REPLACE')
})

test('a page with one level keeps only its own key', () => {
  const { result } = renderHook(hook('area'), { wrapper: at('/developer?area=api&sub=keep') })
  expect(result.current.tabs.sub).toBeNull()
  act(() => result.current.tabs.onChange('tools'))
  expect(new URLSearchParams(result.current.location.search).get('area')).toBe('tools')
  // Not its key: left alone.
  expect(new URLSearchParams(result.current.location.search).get('sub')).toBe('keep')
})
