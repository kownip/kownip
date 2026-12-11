import { afterEach, expect, test, vi } from 'vitest'
import { saveAppearance } from './appearanceDoc'

afterEach(() => vi.unstubAllGlobals())

test('a change is merged into the stored document, keeping the rest', async () => {
  const sent: unknown[] = []
  vi.stubGlobal('fetch', vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === 'PUT') { sent.push(JSON.parse(String(init.body))); return new Response('{}', { status: 200 }) }
    return new Response(JSON.stringify({ value: { version: 1, scheme: 'ocean', cardSize: 'large' } }), { status: 200 })
  }))
  await saveAppearance({ keyboardHelpButton: false })
  expect(sent).toEqual([{ value: { version: 1, scheme: 'ocean', cardSize: 'large', keyboardHelpButton: false } }])
})

test('with nothing stored yet it starts a new document', async () => {
  const sent: unknown[] = []
  vi.stubGlobal('fetch', vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === 'PUT') { sent.push(JSON.parse(String(init.body))); return new Response('{}', { status: 200 }) }
    return new Response(JSON.stringify({ error: { code: 'no_preference', message: 'none' } }), { status: 404 })
  }))
  await saveAppearance({ keyboardHelpButton: true })
  expect(sent).toEqual([{ value: { version: 1, keyboardHelpButton: true } }])
})
