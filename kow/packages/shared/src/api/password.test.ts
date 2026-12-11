import { expect, test } from 'vitest'
import { passwordRefusal } from './password'
import { ApiError } from './request'

test('a rate-limited password change reads Retry-After like the sign-in page', () => {
  expect(passwordRefusal(new ApiError(429, 'too_many_attempts', 'x', undefined, 1))).toEqual({ text: 'Too many attempts. Try again in 1 second.' })
  expect(passwordRefusal(new ApiError(429, 'too_many_attempts', 'x', undefined, 600))).toEqual({ text: 'Too many attempts. Try again in 10 minutes.' })
  expect(passwordRefusal(new ApiError(429, 'too_many_attempts', 'x'))).toEqual({ text: 'Too many attempts. Try again shortly.' })
})
