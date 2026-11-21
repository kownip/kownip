import { describeError } from './errors'
import { ApiError } from './request'

/** The rules moss states in its plan (12): a form checks them first so a typo costs no request. */
export const PASSWORD_MIN = 12
export const PASSWORD_MAX_BYTES = 1024
export const PASSWORD_HINT = 'At least 12 characters. No other rules.'

export type PasswordField = 'current' | 'next' | 'confirm'
export interface PasswordRefusal { field?: PasswordField; text: string }

/** What the person sees for a refusal. The server answers a wrong current password and a missing session with
    different codes, and counts wrong guesses against the same limit as signing in. */
export function passwordRefusal(error: unknown): PasswordRefusal {
  if (error instanceof ApiError) {
    if (error.code === 'invalid_credentials') return { field: 'current', text: 'That is not your current password.' }
    if (error.code === 'too_many_attempts') {
      return { text: error.retryAfter ? `Too many attempts. Try again in ${error.retryAfter} seconds.` : 'Too many attempts. Try again in a while.' }
    }
    if (error.status === 400) return { field: 'next', text: PASSWORD_HINT }
  }
  return { text: `Couldn't change the password. ${describeError(error, '').message}` }
}

/** Checked before sending, so a typo costs no request (and no guess against the limit). */
export function passwordProblem(f: { current: string; next: string; confirm: string }): PasswordRefusal | null {
  if (!f.current) return { field: 'current', text: 'Enter your current password.' }
  if (f.next.length < PASSWORD_MIN || new TextEncoder().encode(f.next).length > PASSWORD_MAX_BYTES) return { field: 'next', text: PASSWORD_HINT }
  if (f.next === f.current) return { field: 'next', text: 'Choose a password you are not using now.' }
  if (f.confirm !== f.next) return { field: 'confirm', text: 'The two new passwords do not match.' }
  return null
}
