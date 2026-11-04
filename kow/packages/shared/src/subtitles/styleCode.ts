// Sharing a style as text: `KOWSUB1.<payload>.<check>`. The payload is the style as JSON in base64url, the
// check is a CRC-32 of it so a truncated or mistyped code is caught before anything is imported. No server is
// involved. A decoded style goes through normalizeStyle, so a hand-made code cannot put anything else into it.
import { normalizeStyle, type SubtitleStyle } from './style'

const PREFIX = 'KOWSUB1'
/** A code longer than this is refused without decoding; real ones are a few hundred characters. */
const MAX_CODE_LENGTH = 2048
const MAX_NAME_LENGTH = 40

export type StyleCodeFailure = 'empty' | 'format' | 'checksum' | 'invalid'

export type StyleCodeResult =
  | { ok: true; style: SubtitleStyle; name?: string }
  | { ok: false; reason: StyleCodeFailure }

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff
  for (const byte of bytes) {
    crc ^= byte
    for (let i = 0; i < 8; i++) crc = crc & 1 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1
  }
  return (crc ^ 0xffffffff) >>> 0
}

const check = (payload: string) => crc32(new TextEncoder().encode(payload)).toString(36).padStart(7, '0')

function toBase64Url(text: string): string {
  let binary = ''
  for (const byte of new TextEncoder().encode(text)) binary += String.fromCharCode(byte)
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

function fromBase64Url(payload: string): string {
  const padded = payload.replace(/-/g, '+').replace(/_/g, '/').padEnd(Math.ceil(payload.length / 4) * 4, '=')
  const binary = atob(padded)
  return new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(binary, (c) => c.charCodeAt(0)))
}

/** The style as a shareable code. `name` (up to 40 characters) travels with it. */
export function exportStyleCode(style: SubtitleStyle, name?: string): string {
  const fields = Object.fromEntries(Object.entries(normalizeStyle(style)).filter(([key]) => key !== 'version'))
  const label = name?.trim().slice(0, MAX_NAME_LENGTH)
  const payload = toBase64Url(JSON.stringify(label ? { n: label, s: fields } : { s: fields }))
  return `${PREFIX}.${payload}.${check(payload)}`
}

/** Read a code someone pasted. Whitespace and line breaks inside it are ignored. */
export function importStyleCode(input: string): StyleCodeResult {
  const code = input.replace(/\s+/g, '')
  if (!code) return { ok: false, reason: 'empty' }
  if (code.length > MAX_CODE_LENGTH) return { ok: false, reason: 'format' }
  const parts = code.split('.')
  if (parts.length !== 3 || parts[0] !== PREFIX || !/^[A-Za-z0-9_-]+$/.test(parts[1] ?? '')) return { ok: false, reason: 'format' }
  const [, payload = '', sum = ''] = parts
  if (sum !== check(payload)) return { ok: false, reason: 'checksum' }
  try {
    const doc: unknown = JSON.parse(fromBase64Url(payload))
    if (typeof doc !== 'object' || doc === null || Array.isArray(doc)) return { ok: false, reason: 'invalid' }
    const { n, s } = doc as { n?: unknown; s?: unknown }
    if (typeof s !== 'object' || s === null || Array.isArray(s)) return { ok: false, reason: 'invalid' }
    // Whatever preset it started from, an imported style is the person's own until they choose a preset.
    const style = { ...normalizeStyle(s), preset: 'custom' }
    const name = typeof n === 'string' ? n.trim().slice(0, MAX_NAME_LENGTH) : ''
    return name ? { ok: true, style, name } : { ok: true, style }
  } catch {
    return { ok: false, reason: 'invalid' }
  }
}
