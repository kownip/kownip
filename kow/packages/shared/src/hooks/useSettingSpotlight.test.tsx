import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook, screen } from '@testing-library/react'
import type { ReactNode } from 'react'
import { MemoryRouter, useLocation } from 'react-router'
import { useSettingSpotlight } from './useSettingSpotlight'

const scrollIntoView = Element.prototype.scrollIntoView
afterEach(() => {
  cleanup()
  Element.prototype.scrollIntoView = scrollIntoView
})

function Address() {
  return <output aria-label="Address">{useLocation().search}</output>
}

const at = (entry: string) => ({ children }: { children: ReactNode }) => (
  <MemoryRouter initialEntries={[entry]}>
    <ul>
      <li data-setting="other" />
      <li data-setting="sub-style" />
    </ul>
    <Address />
    {children}
  </MemoryRouter>
)

test('finds the row the link names, scrolls it to the middle, and close drops `setting` from the address', () => {
  const scroll = vi.fn()
  Element.prototype.scrollIntoView = scroll
  const { result } = renderHook(() => useSettingSpotlight('sub-style'), { wrapper: at('/prefs?tab=video&setting=sub-style') })
  const row = document.querySelector('[data-setting="sub-style"]')
  expect(result.current.find()).toBe(row)
  expect(scroll).toHaveBeenCalledTimes(1)
  expect(scroll.mock.contexts[0]).toBe(row)
  expect(scroll).toHaveBeenCalledWith({ block: 'center' })
  act(() => result.current.close())
  expect(screen.getByRole('status', { name: 'Address' })).toHaveTextContent('?tab=video')
})

test('with no target, or one not on the page, it finds nothing', () => {
  const { result, rerender } = renderHook(({ target }: { target: string | null }) => useSettingSpotlight(target), {
    wrapper: at('/prefs'),
    initialProps: { target: null as string | null },
  })
  expect(result.current.find()).toBeNull()
  rerender({ target: 'missing' })
  expect(result.current.find()).toBeNull()
})
