// Where the suite finds things. Every path and credential can be set by an environment variable.
import { existsSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

/** The kow folder. */
export const KOW = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')

/** Walks up from kow until `rel` exists, so the same default works in the main checkout and in a worktree. */
function findUp(rel: string): string | undefined {
  for (let dir = KOW; ; dir = dirname(dir)) {
    const candidate = join(dir, rel)
    if (existsSync(candidate)) return candidate
    if (dirname(dir) === dir) return undefined
  }
}

/** The moss binary. Default: `target/debug/moss` in the repo root. */
export function mossBinary(): string {
  const bin = process.env.E2E_MOSS_BIN ?? findUp('target/debug/moss')
  if (!bin || !existsSync(bin)) {
    throw new Error('Cannot find the moss binary. Build it (cargo build -p moss --bin moss in the repo root) or set E2E_MOSS_BIN to its path.')
  }
  return bin
}

/** The data folder that is copied for each run. Default: the `.data` folder of the kownip checkout. */
export function dataSource(): string {
  const dir = process.env.E2E_DATA_SRC ?? findUp('.data/moss.db')?.replace(/\/moss\.db$/, '')
  if (!dir || !existsSync(join(dir, 'moss.db'))) {
    throw new Error('Cannot find a moss data folder (one that holds moss.db). Set E2E_DATA_SRC to it.')
  }
  return dir
}

export const ADMIN = {
  username: process.env.E2E_ADMIN_USER ?? 'admin',
  password: process.env.E2E_ADMIN_PASSWORD ?? 'password12341234',
}

/** The title the room plays. A short movie keeps the runs short. */
export const MOVIE_TITLE = process.env.E2E_MOVIE ?? 'The Biggest Little Farm: The Return'

/** The ports that a developer's own servers use. The suite never takes them. */
export const RESERVED_PORTS = new Set([8080, 5174, 18080, 18090, 5175])

/** Servers started by the global setup are described here for the workers. */
export interface Servers {
  mossUrl: string
  appUrl: string
  dataDir: string
  pids: number[]
}

export const STATE_FILE = join(KOW, 'e2e', '.state', 'servers.json')

export function servers(): Servers {
  const url = process.env.E2E_APP_URL
  const moss = process.env.E2E_MOSS_URL
  const dir = process.env.E2E_DATA_DIR
  if (!url || !moss || !dir) throw new Error('The e2e servers are not running. Run the suite with `npm run e2e`.')
  return { appUrl: url, mossUrl: moss, dataDir: dir, pids: [] }
}
