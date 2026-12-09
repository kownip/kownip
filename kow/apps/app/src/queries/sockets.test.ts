import { expect, test } from 'vitest'
import { loungeSocketUrl } from './lounges'
import { eventsSocketUrl, socketUrl } from './sockets'

const page = { protocol: 'https:', host: 'media.example:8443' }

test('the scheme follows the API base, or the page when the base is empty', () => {
  expect(socketUrl('/api/v1/events', '', page)).toBe('wss://media.example:8443/api/v1/events')
  expect(socketUrl('/api/v1/events', '', { protocol: 'http:', host: 'lan:23976' })).toBe('ws://lan:23976/api/v1/events')
  expect(socketUrl('/api/v1/events', 'http://moss.lan:8080/', page)).toBe('ws://moss.lan:8080/api/v1/events')
  expect(socketUrl('/api/v1/events', 'https://example.com/kownip/', page)).toBe('wss://example.com/kownip/api/v1/events')
  expect(socketUrl('/api/v1/events', '/moss', page)).toBe('wss://media.example:8443/moss/api/v1/events')
})

test('the event stream and room addresses', () => {
  expect(eventsSocketUrl('', page)).toBe('wss://media.example:8443/api/v1/events')
  expect(loungeSocketUrl('7', 'abc', '', page)).toBe('wss://media.example:8443/api/v1/lounges/7/ws?code=abc')
  expect(loungeSocketUrl('7', undefined, '', page)).toBe('wss://media.example:8443/api/v1/lounges/7/ws')
})
