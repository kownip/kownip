import type { components } from '@kow/shared'

type Result = components['schemas']['OIDCInteractionResult']

const BLOCKED = new Set(['javascript:', 'data:', 'vbscript:'])

/** True when `target` can be a place to send the browser. moss checks the address too; this is a second check. */
export function safeRedirect(target: string): boolean {
  try {
    return !BLOCKED.has(new URL(target, window.location.href).protocol.toLowerCase())
  } catch {
    return false
  }
}

/** Sends the browser back to the app that asked: a plain redirect for `query`, a POST of the answer for `form_post`.
    Returns false, and does nothing, when the address is not safe. */
export function leaveForApp(result: Result): boolean {
  if (!safeRedirect(result.redirect_to)) return false
  if (result.response_mode === 'form_post') {
    const form = document.createElement('form')
    form.method = 'post'
    form.action = result.redirect_to
    for (const { name, value } of result.params) {
      const input = document.createElement('input')
      input.type = 'hidden'
      input.name = name
      input.value = value
      form.appendChild(input)
    }
    document.body.appendChild(form)
    form.submit()
  } else {
    window.location.assign(result.redirect_to)
  }
  return true
}
