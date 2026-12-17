// The 4K film rotation of features/watch-on-demand-4k.md and features/download-movie-usenet.md (server/download.py
// reads and writes the same file). Each run takes a film from films-4k.json that this feature has not used yet; when
// every film is used, the one used longest ago. The used list is kow/e2e/.state/verify-kownip/rotation.json under the
// checkout that holds the skill (git-ignored), or VERIFY_ROTATION.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const SKILL = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const ROTATION_FILE = process.env.VERIFY_ROTATION ?? join(SKILL, '..', '..', '..', 'kow', 'e2e', '.state', 'verify-kownip', 'rotation.json')
const POOL = JSON.parse(readFileSync(join(SKILL, 'films-4k.json'), 'utf8')).films

export function readRotation() {
  return existsSync(ROTATION_FILE) ? JSON.parse(readFileSync(ROTATION_FILE, 'utf8')) : {}
}

export function writeRotation(all) {
  mkdirSync(dirname(ROTATION_FILE), { recursive: true })
  writeFileSync(ROTATION_FILE, JSON.stringify(all, null, 2))
}

/** The next film for `feature`, written to the used list at once, so a run that fails still moves the rotation on. */
export function pickFilm(feature, run) {
  const all = readRotation()
  const mine = all[feature] ?? { used: [] }
  const last = new Map(mine.used.map((u) => [u.title, u.at]))
  const fresh = POOL.filter((f) => !last.has(f.title))
  const film = fresh.length ? fresh[Math.floor(Math.random() * fresh.length)] : [...POOL].sort((a, b) => last.get(a.title).localeCompare(last.get(b.title)))[0]
  mine.used = [...mine.used.filter((u) => u.title !== film.title), { title: film.title, year: film.year, at: new Date().toISOString(), run }]
  all[feature] = mine
  writeRotation(all)
  return film
}

/** Records how this feature's last film ended: the outcome, and the triage of a failure. */
export function recordOutcome(feature, title, outcome) {
  const all = readRotation()
  const u = all[feature]?.used.find((x) => x.title === title)
  if (u) Object.assign(u, outcome)
  writeRotation(all)
}
