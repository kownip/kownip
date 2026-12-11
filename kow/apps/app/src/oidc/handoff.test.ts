import { afterEach, expect, test, vi } from 'vitest'
import { leaveForApp, safeRedirect } from './handoff'

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); document.body.innerHTML = '' })

test('a query answer goes to the address with location.assign', () => {
  const assign = vi.fn()
  vi.stubGlobal('location', { href: 'http://kow.test/app/', assign })
  expect(leaveForApp({ redirect_to: 'https://app.test/cb?code=1', response_mode: 'query', params: [] })).toBe(true)
  expect(assign).toHaveBeenCalledWith('https://app.test/cb?code=1')
})

test('a form_post answer submits a form with one hidden input per parameter', () => {
  const submit = vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => {})
  expect(leaveForApp({ redirect_to: 'https://app.test/cb', response_mode: 'form_post', params: [{ name: 'code', value: 'a' }, { name: 'state', value: 'b"c' }] })).toBe(true)
  const sent = submit.mock.contexts[0] as HTMLFormElement
  expect(sent.method).toBe('post')
  expect(sent.action).toBe('https://app.test/cb')
  expect([...sent.querySelectorAll('input')].map((i) => [i.type, i.name, i.value])).toEqual([['hidden', 'code', 'a'], ['hidden', 'state', 'b"c']])
})

test('javascript:, data: and vbscript: addresses are refused', () => {
  const assign = vi.fn()
  vi.stubGlobal('location', { href: 'http://kow.test/app/', assign })
  for (const redirect_to of ['javascript:alert(1)', ' JavaScript:alert(1)', 'data:text/html,x', 'vbscript:x', 'http://']) {
    expect(leaveForApp({ redirect_to, response_mode: 'query', params: [] })).toBe(false)
  }
  expect(assign).not.toHaveBeenCalled()
  expect(safeRedirect('com.example.app:/callback')).toBe(true)
})
