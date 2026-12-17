import { defineTextKey, readStored, writeStored } from '@kow/shared'
import { randomId } from '../randomId'
import { APP_KEYS } from '../storageKeys'

/** A random id for this browser, as plain text. */
const DEVICE = defineTextKey(APP_KEYS.watchTogetherDevice, '', (v) => v || undefined, (id) => id)

/** A random id for this browser, made once and kept. Moss keys a member on the user and this id. */
export function deviceId(): string {
  const saved = readStored(DEVICE)
  if (saved) return saved
  const id = randomId()
  writeStored(DEVICE, id)
  return id
}
