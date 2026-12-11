import { expect, test } from 'vitest'
import { ApiError } from './request'
import { CALLBACK_CODES, callbackErrorText, startErrorText, unreachableClass, unreachableText } from './externalSignIn'

test('every callback code has its own text', () => {
  const general = callbackErrorText('something_new')
  for (const code of CALLBACK_CODES) expect(callbackErrorText(code, 'Pocket ID')).not.toBe(general)
})

test('a text with no label says "the provider"', () => {
  expect(callbackErrorText('signin_provider_error')).toBe('The provider could not sign you in. Try again later.')
  expect(callbackErrorText('signin_provider_error', 'Authelia')).toBe('Authelia could not sign you in. Try again later.')
})

test('the unreachable classes become plain words', () => {
  expect(unreachableText('http_status 502')).toBe('The provider answered with HTTP status 502.')
  expect(unreachableText('tls')).toMatch(/CA certificate/)
  expect(unreachableText('issuer_mismatch')).toMatch(/different issuer/)
  expect(unreachableText('new_class')).toBe('kownip cannot use the provider.')
})

test('unreachableClass reads details.class', () => {
  expect(unreachableClass(new ApiError(502, 'signin_provider_unreachable', 'x', { class: 'dns' }))).toBe('dns')
  expect(unreachableClass(new ApiError(409, 'issuer_taken', 'x'))).toBeUndefined()
})

test('a rate limit says how long to wait', () => {
  expect(startErrorText(new ApiError(429, 'rate_limited', 'x', undefined, 30), 'Pocket ID')).toBe('Too many sign-in attempts from this device. Try again in 30 seconds.')
})
