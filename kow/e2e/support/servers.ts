// Starts and stops moss (on a throwaway copy of the data) and the kow dev server (proxying to that moss).
import { spawn, type ChildProcess } from 'node:child_process'
import { cpSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { REPO, RESERVED_PORTS, STATE_FILE, dataSource, mossBinary, type Servers } from './env'

export async function freePort(): Promise<number> {
  for (let i = 0; i < 50; i++) {
    const port = await new Promise<number>((resolve, reject) => {
      const s = createServer()
      s.once('error', reject)
      s.listen(0, '127.0.0.1', () => {
        const p = (s.address() as { port: number }).port
        s.close(() => resolve(p))
      })
    })
    if (!RESERVED_PORTS.has(port)) return port
  }
  throw new Error('no free port')
}

async function waitFor(url: string, what: string, ms: number, child: ChildProcess): Promise<void> {
  const end = Date.now() + ms
  while (Date.now() < end) {
    if (child.exitCode !== null) throw new Error(`${what} exited with code ${child.exitCode} before it was ready`)
    try {
      if ((await fetch(url)).ok) return
    } catch { /* not up yet */ }
    await new Promise((r) => setTimeout(r, 300))
  }
  throw new Error(`${what} was not ready at ${url} after ${ms / 1000} s`)
}

function launch(cmd: string, args: string[], env: NodeJS.ProcessEnv, cwd: string, logFile: string): ChildProcess {
  const log = createWriteStream(logFile)
  // detached: its own process group, so the whole tree (npm, vite, ffmpeg) can be stopped together
  const child = spawn(cmd, args, { cwd, env: { ...process.env, ...env }, detached: true, stdio: ['ignore', 'pipe', 'pipe'] })
  child.stdout?.pipe(log)
  child.stderr?.pipe(log)
  return child
}

/** Copies the data folder without the download clients and indexers: moss starts background jobs by itself, and a copy
    would use the same Usenet and indexer accounts as the real server. */
function copyData(source: string, dataDir: string) {
  cpSync(source, dataDir, { recursive: true })
  const db = new DatabaseSync(join(dataDir, 'moss.db')) // foreign keys are on: what belongs to an indexer goes with it
  try { db.exec('BEGIN; DELETE FROM download_clients; DELETE FROM indexers; COMMIT') } finally { db.close() }
}

export async function startServers(): Promise<Servers> {
  await stopServers() // servers that an earlier, killed run left behind
  const bin = mossBinary()
  const source = dataSource()
  const root = mkdtempSync(join(tmpdir(), 'kownip-e2e-'))
  const dataDir = join(root, 'data')
  copyData(source, dataDir) // like `./dev clean`: the real data is never touched
  const logs = join(REPO, 'e2e', '.state')
  mkdirSync(logs, { recursive: true })

  const mossPort = await freePort()
  const appPort = await freePort()
  const mossUrl = `http://127.0.0.1:${mossPort}`
  const appUrl = `http://127.0.0.1:${appPort}`
  const pids: number[] = []
  const save = () => writeFileSync(STATE_FILE, JSON.stringify({ pids, root }))

  const moss = launch(bin, [], { KOWNIP_SERVER_HTTP_ADDR: `127.0.0.1:${mossPort}`, KOWNIP_SERVER_DATA_DIR: dataDir }, root, join(logs, 'moss.log'))
  pids.push(moss.pid!)
  save()
  try {
    await waitFor(`${mossUrl}/healthz`, 'moss', 90_000, moss)
    const vite = join(REPO, 'node_modules', '.bin', 'vite')
    const kow = launch(vite, ['--host', '127.0.0.1', '--port', String(appPort), '--strictPort'],
      { KOW_API_TARGET: mossUrl, FORCE_COLOR: '0' }, join(REPO, 'apps', 'app'), join(logs, 'kow.log'))
    pids.push(kow.pid!)
    save()
    await waitFor(`${appUrl}/app/`, 'the kow dev server', 60_000, kow)
    // Vite builds on the first request: ask for the entry once so the first test does not pay for it.
    await fetch(`${appUrl}/src/main.tsx`)
    await fetch(`${appUrl}/src/player/timelineOffset.ts`)
  } catch (err) {
    await stopServers()
    throw err
  }
  return { mossUrl, appUrl, dataDir, pids }
}

/** Stops what the setup started. It reads the state file, so it also works from the teardown process. */
export async function stopServers(): Promise<void> {
  if (!existsSync(STATE_FILE)) return
  const { pids, root } = JSON.parse(readFileSync(STATE_FILE, 'utf8')) as { pids: number[]; root: string }
  const signal = (sig: NodeJS.Signals) => {
    for (const pid of pids.toReversed()) {
      try { process.kill(-pid, sig) } catch { /* already gone */ }
    }
  }
  const alive = () => pids.some((pid) => { try { process.kill(-pid, 0); return true } catch { return false } })
  signal('SIGTERM')
  for (let i = 0; i < 20 && alive(); i++) await new Promise((r) => setTimeout(r, 250))
  if (alive()) signal('SIGKILL')
  if (root.startsWith(tmpdir()) && dirname(root) !== root) rmSync(root, { recursive: true, force: true })
  rmSync(STATE_FILE, { force: true })
}
