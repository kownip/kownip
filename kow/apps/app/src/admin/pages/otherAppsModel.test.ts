import { expect, test } from 'vitest'
import { ApiError } from '@kow/shared'
import { davUrl, isHttps, keyLabel, plainReason, refusedField, serverAddress, usableKeys } from './otherAppsModel'

const refusal = (code: string, details?: unknown) => new ApiError(400, code, code, details)

test('plainReason turns setting names into words and makes a sentence', () => {
  expect(plainReason('the export needs a folder')).toBe('The export needs a folder.')
  expect(plainReason('KOWNIP_EXPORT_STRM_DIR must be an absolute path')).toBe('The folder must be an absolute path.')
  expect(plainReason('the export needs a base URL; set this or KOWNIP_SERVER_PUBLIC_URL')).toBe('The export needs a base URL; set this or the public URL.')
  expect(plainReason('Already a sentence.')).toBe('Already a sentence.')
  expect(plainReason('mounting the library needs the NFS export on (KOWNIP_EXPORT_NFS_ENABLED) and a mount key (KOWNIP_EXPORT_MOUNT_KEY)'))
    .toBe('Mounting the library needs the NFS export on and a mount key.')
  expect(plainReason('KOWNIP_EXPORT_MOUNT_PATH must be an absolute path')).toBe('The folder must be an absolute path.')
  expect(plainReason('  ')).toBe('kownip refused that value.')
})

test('refusedField puts invalid_value on the setting moss names', () => {
  expect(refusedField(refusal('invalid_value', { key: 'KOWNIP_EXPORT_STRM_KEY', reason: 'the access key is revoked' }), 'KOWNIP_EXPORT_STRM_ENABLED'))
    .toEqual({ key: 'KOWNIP_EXPORT_STRM_KEY', message: 'The access key is revoked.' })
  expect(refusedField(refusal('invalid_value'), 'KOWNIP_EXPORT_STRM_DIR')).toEqual({ key: 'KOWNIP_EXPORT_STRM_DIR', message: 'kownip refused that value.' })
  expect(refusedField(refusal('invalid_setting'), 'X').key).toBe('X')
})

test('the server address is the public URL, else the origin, without a trailing slash', () => {
  expect(serverAddress('https://media.example.com/', 'http://localhost:5174')).toBe('https://media.example.com')
  expect(serverAddress('  ', 'http://localhost:5174')).toBe('http://localhost:5174')
  expect(serverAddress(undefined, 'http://localhost:5174')).toBe('http://localhost:5174')
  expect(davUrl('https://media.example.com', 'x')).toBe('https://media.example.com/dav/library/')
})

test('isHttps', () => {
  expect(isHttps('https://a.example/dav/library/')).toBe(true)
  expect(isHttps('http://a.example/dav/library/')).toBe(false)
  expect(isHttps('not a url')).toBe(false)
})

test('usableKeys drops revoked keys and sorts by name; keyLabel names the user', () => {
  const k = (name: string, revoked_at: string | null) => ({ id: name, name, user_id: 'u', username: 'linus', created_at: '', last_used_at: null, revoked_at })
  expect(usableKeys([k('b', null), k('a', null), k('c', '2026-01-01T00:00:00Z')]).map((x) => x.name)).toEqual(['a', 'b'])
  expect(keyLabel(k('Jellyfin', null))).toBe('Jellyfin (linus)')
  expect(keyLabel(k('Old', '2026-01-01T00:00:00Z'))).toBe('Old (linus) · revoked')
})
