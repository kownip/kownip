#!/usr/bin/env node
// verify-kownip: start a private moss and kow, check them, drive journeys in a browser, and stop them.
// Usage (from anywhere):
//   node <skill>/bin/verify-kownip.mjs launch
//   node <skill>/bin/verify-kownip.mjs doctor
//   node <skill>/bin/verify-kownip.mjs drive <journey name or path to .mjs> [--phone]
//   node <skill>/bin/verify-kownip.mjs stop
// VERIFY_KOW_DIR=<worktree>/kow serves that checkout; set it on every command of the run.
// Read SKILL.md next to this folder before you use it.
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { closeSync, cpSync, createWriteStream, openSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { basename, dirname, isAbsolute, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const SKILL = resolve(dirname(fileURLToPath(import.meta.url)), '..')
// The kow folder to serve: the one in this skill's own checkout, or VERIFY_KOW_DIR (a worktree's kow, to verify a branch).
const KOW = process.env.VERIFY_KOW_DIR ? resolve(process.env.VERIFY_KOW_DIR) : resolve(SKILL, '..', '..', '..', 'kow')
const STATE_DIR = join(KOW, 'e2e', '.state', 'verify-kownip')
const STATE_FILE = join(STATE_DIR, 'state.json')
const ROOT_PREFIX = 'kownip-verify-'
// The ports of the developer's own servers (./dev, the e2e suite). Never take them.
const RESERVED = new Set([8080, 5174, 4174, 5175, 18080, 18090, 23976])
const ADMIN = { username: process.env.VERIFY_ADMIN_USER ?? 'admin', password: process.env.VERIFY_ADMIN_PASSWORD ?? 'password12341234' }
// The data that moss needs to show the catalog. Not copied: backups, logs, the Usenet cache, transcode output.
const COPIED = ['settings.toml', 'oidc', 'segments', 'images']
// What the moss binary is built from, from the repo root. A commit that changes nothing here needs no rebuild.
const MOSS_SOURCES = ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'src', 'crates', 'infinidysk', 'vendor', 'migrations', 'api']

function die(msg) { console.error(`verify-kownip: ${msg}`); process.exit(1) }
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** Walks up from the served kow folder, then from this skill's own checkout, until `rel` exists. A worktree often has
    no moss build and no `.data` above it; the skill's checkout (the main one) does. */
function findUp(rel) {
  for (const start of [KOW, resolve(SKILL, '..', '..', '..')]) {
    for (let dir = start; ; dir = dirname(dir)) {
      if (existsSync(join(dir, rel))) return join(dir, rel)
      if (dirname(dir) === dir) break
    }
  }
  return undefined
}
const mossBinary = () => process.env.VERIFY_MOSS_BIN ?? findUp('target/debug/moss') ?? die('no moss binary: run `cargo build -p moss --bin moss` in the repo root, or set VERIFY_MOSS_BIN')
const dataSource = () => process.env.VERIFY_DATA_SRC ?? findUp('.data/moss.db')?.replace(/\/moss\.db$/, '') ?? die('no data folder with moss.db: set VERIFY_DATA_SRC')

const readState = () => (existsSync(STATE_FILE) ? JSON.parse(readFileSync(STATE_FILE, 'utf8')) : null)
const groupAlive = (pid) => { try { process.kill(-pid, 0); return true } catch { return false } }

async function freePort() {
  for (let i = 0; i < 50; i++) {
    const port = await new Promise((ok, fail) => {
      const s = createServer().once('error', fail)
      s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => ok(p)) })
    })
    if (!RESERVED.has(port)) return port
  }
  die('no free port')
}

async function waitOk(url, what, ms, child) {
  const end = Date.now() + ms
  while (Date.now() < end) {
    if (child && child.exitCode !== null) throw new Error(`${what} exited with code ${child.exitCode}; see its log`)
    try { if ((await fetch(url)).ok) return } catch { /* not up yet */ }
    await sleep(300)
  }
  throw new Error(`${what} not ready at ${url} after ${ms / 1000} s`)
}

async function start(cmd, args, env, cwd, log) {
  const fd = openSync(log, 'a')
  // detached and unref'd, with output straight to the log file: the server outlives this command, in its own
  // process group, so stop() ends the whole tree and nothing else.
  const child = spawn(cmd, args, { cwd, env: { ...process.env, ...env }, detached: true, stdio: ['ignore', fd, fd] })
  closeSync(fd)
  await once(child, 'spawn') // throws when the command cannot start: such a child has no pid
  child.unref()
  return child
}

/** A moss API session: sign in, then JSON calls with its cookie. */
async function session(base, user) {
  const res = await fetch(`${base}/api/v1/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(user) })
  if (!res.ok) throw new Error(`sign-in as ${user.username} failed: ${res.status}`)
  const cookie = res.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ')
  const call = async (method, path, body) => {
    const r = await fetch(`${base}${path}`, { method, headers: { cookie, ...(body ? { 'content-type': 'application/json' } : {}) }, body: body ? JSON.stringify(body) : undefined })
    if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`)
    return r.status === 204 ? null : r.json()
  }
  return { get: (p) => call('GET', p), post: (p, b) => call('POST', p, b), put: (p, b) => call('PUT', p, b) }
}

/** A consistent copy of the data, without download clients and indexers (as `./dev clean` does): moss starts
    background work by itself, and on a copy it would use the real accounts (the Usenet account has a hard limit). */
async function copyData(src, dest) {
  const { DatabaseSync } = await import('node:sqlite')
  mkdirSync(dest, { recursive: true })
  const live = new DatabaseSync(join(src, 'moss.db'), { readOnly: true })
  try { live.exec(`VACUUM INTO '${join(dest, 'moss.db').replaceAll("'", "''")}'`) } finally { live.close() }
  const db = new DatabaseSync(join(dest, 'moss.db'))
  try {
    db.exec('PRAGMA foreign_keys = ON; BEGIN; DELETE FROM download_clients; DELETE FROM indexers; COMMIT')
    const left = db.prepare('SELECT (SELECT count(*) FROM download_clients) + (SELECT count(*) FROM indexers) AS n').get().n
    if (left !== 0) throw new Error('download clients or indexers are still in the copy')
  } finally { db.close() }
  for (const name of COPIED) {
    const from = join(src, name)
    if (!existsSync(from)) continue
    // APFS clone on macOS: instant, and a write in the copy never reaches the original.
    if (process.platform === 'darwin') execFileSync('cp', ['-cR', from, dest])
    else cpSync(from, join(dest, name), { recursive: true })
  }
}

async function launch() {
  const old = readState()
  if (old && old.pids.some(groupAlive)) die(`run ${old.run} is still up (${old.appUrl}). Run \`stop\` first.`)
  if (old) rmSync(STATE_FILE)
  const bin = mossBinary()
  const src = dataSource()
  const run = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
  const evidence = join(STATE_DIR, 'evidence', run)
  mkdirSync(evidence, { recursive: true })
  const root = mkdtempSync(join(tmpdir(), ROOT_PREFIX))
  const data = join(root, 'data')
  const state = { run, root, evidence, pids: [], mossBin: bin, mossBinMtime: statSync(bin).mtimeMs, dataSrc: src }
  const save = () => writeFileSync(STATE_FILE, JSON.stringify(state, null, 2))
  save()
  try {
    await copyData(src, data)
    const mossPort = await freePort()
    const appPort = await freePort()
    state.mossUrl = `http://127.0.0.1:${mossPort}`
    state.appUrl = `http://127.0.0.1:${appPort}`
    const moss = await start(bin, [], { KOWNIP_SERVER_HTTP_ADDR: `127.0.0.1:${mossPort}`, KOWNIP_SERVER_DATA_DIR: data }, root, join(evidence, 'moss.log'))
    state.pids.push(moss.pid)
    save()
    await waitOk(`${state.mossUrl}/healthz`, 'moss', 120_000, moss)
    const kow = await start(join(KOW, 'node_modules', '.bin', 'vite'), ['--host', '127.0.0.1', '--port', String(appPort), '--strictPort'],
      { KOW_API_TARGET: state.mossUrl, FORCE_COLOR: '0' }, join(KOW, 'apps', 'app'), join(evidence, 'kow.log'))
    state.pids.push(kow.pid)
    save()
    await waitOk(`${state.appUrl}/app/`, 'kow', 60_000, kow)
    await fetch(`${state.appUrl}/src/main.tsx`) // Vite compiles on the first request; do it now, not in the first drive.

    // Usable means: the admin can sign in, nothing can download, a viewer exists and search answers for them.
    const admin = await session(state.mossUrl, ADMIN)
    const clients = await admin.get('/api/v1/admin/download-clients')
    const indexers = await admin.get('/api/v1/admin/indexers')
    if ((clients.items ?? clients).length || (indexers.items ?? indexers).length) throw new Error('the copy has download clients or indexers')
    const username = `verify${run.replace(/\D/g, '').slice(-10)}`
    const viewer = { username, password: `${username}pass1234` }
    const made = await admin.post('/api/v1/admin/users', viewer)
    const libraries = await admin.get('/api/v1/libraries')
    for (const lib of libraries.items ?? libraries) {
      const url = `/api/v1/admin/libraries/${lib.id}/access`
      const access = await admin.get(url)
      await admin.put(url, { ...access, user_ids: [...access.user_ids, made.id] })
    }
    state.viewer = viewer
    state.admin = ADMIN
    save()
    const v = await session(state.mossUrl, viewer)
    const probe = (libraries.items ?? libraries)[0]?.name
    for (let i = 0; probe; i++) {
      const hits = await v.get(`/api/v1/search?q=${encodeURIComponent(probe)}&limit=5`)
      if (hits.items.length) break
      if (i > 100) throw new Error(`search finds nothing for "${probe}" after 30 s`)
      await sleep(300)
    }
  } catch (err) {
    console.error(`verify-kownip: launch failed: ${err.message}`)
    await stop({ quiet: true })
    process.exit(1)
  }
  console.log(JSON.stringify({ run, appUrl: state.appUrl, mossUrl: state.mossUrl, mossBin: bin, evidence, viewer: state.viewer.username, admin: ADMIN.username }, null, 2))
}

async function doctor() {
  const s = readState() ?? die('nothing is running (no state file). Run `launch`.')
  const problems = []
  const check = async (what, fn) => {
    try { const note = await fn(); console.log(`ok    ${what}${note ? ` (${note})` : ''}`) } catch (e) { problems.push(what); console.log(`FAIL  ${what}: ${e.message}`) }
  }
  await check('processes', () => { const dead = s.pids.filter((p) => !groupAlive(p)); if (dead.length) throw new Error(`gone: ${dead.join(', ')}`) })
  for (const [name, url, pid] of [['moss', s.mossUrl, s.pids[0]], ['kow', s.appUrl, s.pids[1]]]) {
    await check(`${name} port belongs to this run`, () => {
      const port = new URL(url).port
      const owners = execFileSync('lsof', ['-tnP', `-iTCP:${port}`, '-sTCP:LISTEN'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim().split('\n')
      const groups = owners.map((o) => execFileSync('ps', ['-o', 'pgid=', '-p', o], { encoding: 'utf8' }).trim())
      if (!groups.includes(String(pid))) throw new Error(`port ${port} is held by pid ${owners.join(', ')}, not this run`)
      return url
    })
  }
  await check('moss health', async () => { if (!(await fetch(`${s.mossUrl}/healthz`)).ok) throw new Error('not ok') })
  await check('kow serves the app', async () => { if (!(await fetch(`${s.appUrl}/app/`)).ok) throw new Error('not ok') })
  await check('moss build unchanged since launch', () => {
    if (statSync(s.mossBin).mtimeMs !== s.mossBinMtime) throw new Error('the binary was rebuilt after launch: stop and launch again')
    return new Date(s.mossBinMtime).toISOString()
  })
  await check('moss build is newer than the last moss commit', () => {
    const repo = resolve(dirname(s.mossBin), '..', '..')
    // --first-parent: a merge counts by its own date, not by the older dates of the commits it brings in.
    const committed = Number(execFileSync('git', ['-C', repo, 'log', '-1', '--first-parent', '--format=%ct', '--', ...MOSS_SOURCES], { encoding: 'utf8' }).trim()) * 1000
    // A commit of code that was built before it also lands here. Cargo then compiles nothing and keeps the old time:
    // only after cargo has said the build is current may `touch` mark it so.
    if (s.mossBinMtime < committed) throw new Error(`moss has commits after this build: run \`cargo build -p moss --bin moss\` in ${repo}, then stop and launch. If cargo compiles nothing, the build already has them: \`touch ${s.mossBin}\``)
  })
  await check('admin and viewer sign-in', async () => { await session(s.mossUrl, s.admin); await session(s.mossUrl, s.viewer) })
  await check('no download clients or indexers', async () => {
    const a = await session(s.mossUrl, s.admin)
    const count = (body) => (body.items ?? body).length
    const n = count(await a.get('/api/v1/admin/download-clients')) + count(await a.get('/api/v1/admin/indexers'))
    if (n) throw new Error(`${n} configured`)
  })
  await check('moss has no Usenet connection', () => {
    let out = ''
    try { out = execFileSync('lsof', ['-nP', '-a', '-g', String(s.pids[0]), '-iTCP', '-sTCP:ESTABLISHED'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }) } catch { /* none */ }
    const nntp = out.split('\n').filter((l) => /->\S+:(119|563)\b/.test(l))
    if (nntp.length) throw new Error(nntp.join(' | '))
  })
  if (problems.length) { console.log(`doctor: ${problems.length} problem(s). Do not drive this instance.`); process.exit(1) }
  console.log(`doctor: run ${s.run} is ready at ${s.appUrl}`)
}

async function drive(name, phone) {
  const s = readState() ?? die('nothing is running. Run `launch`, then `doctor`.')
  if (!name) die('name a journey (a file in journeys/) or a path to a .mjs journey')
  const file = name.endsWith('.mjs') ? (isAbsolute(name) ? name : resolve(name)) : join(SKILL, 'journeys', `${name}.mjs`)
  if (!existsSync(file)) die(`no journey at ${file}`)
  // Playwright is installed in kow, and this file is outside kow: resolve it from there.
  const { chromium, expect } = createRequire(join(KOW, 'package.json'))('@playwright/test')
  const out = join(s.evidence, `${basename(file, '.mjs')}${phone ? '-phone' : ''}`)
  rmSync(out, { recursive: true, force: true }) // a new drive of a journey replaces its old evidence, never mixes with it
  mkdirSync(out, { recursive: true })
  const log = createWriteStream(join(out, 'steps.log'))
  const step = (msg) => { const line = `${new Date().toISOString()} ${msg}`; console.log(line); log.write(`${line}\n`) }
  const chrome = ['/Applications/Google Chrome.app', '/opt/google/chrome/chrome'].some(existsSync)
  const browser = await chromium.launch({ headless: true, ...(chrome ? { channel: 'chrome' } : {}) })
  const app = (route = '/') => `${s.appUrl}/app/#${route}`
  /** A signed-in page for `who` ('viewer' or 'admin'), desktop 1280x800 or phone 390x844. */
  const open = async (who = 'viewer', opts = {}) => {
    const small = opts.phone ?? phone
    const context = await browser.newContext(small ? { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } : { viewport: { width: 1280, height: 800 } })
    const res = await context.request.post(`${s.appUrl}/api/v1/auth/login`, { data: who === 'admin' ? s.admin : s.viewer })
    if (!res.ok()) throw new Error(`sign-in as ${who} failed: ${res.status()}`)
    return context.newPage()
  }
  /** Saves the page's ARIA snapshot and a screenshot as <label>.aria.txt and <label>.png. */
  const evidence = async (page, label) => {
    writeFileSync(join(out, `${label}.aria.txt`), `URL: ${page.url()}\n\n${await page.locator('body').ariaSnapshot()}\n`)
    await page.screenshot({ path: join(out, `${label}.png`) })
    step(`evidence ${label}`)
  }
  /** Saves a JSON response body (a side effect a proof can point at) as <label>.json. */
  const saveJson = (label, body) => { writeFileSync(join(out, `${label}.json`), JSON.stringify(body, null, 2)); step(`evidence ${label}.json`) }
  let page
  try {
    const journey = (await import(pathToFileURL(file).href)).default
    page = await open()
    await journey({ page, open, app, expect, step, evidence, saveJson, phone, state: { appUrl: s.appUrl, mossUrl: s.mossUrl } })
    step('PASS')
  } catch (err) {
    step(`FAIL ${err.message.split('\n')[0]}`)
    if (page && !page.isClosed()) await evidence(page, 'failure').catch(() => {})
    log.write(`${err.stack}\n`)
    process.exitCode = 1
  } finally {
    await browser.close()
    log.end()
    console.log(`evidence: ${out}`)
  }
}

async function stop({ quiet = false } = {}) {
  const s = readState()
  if (!s) { if (!quiet) console.log('nothing to stop'); return }
  const signal = (sig) => { for (const pid of [...s.pids].reverse()) { try { process.kill(-pid, sig) } catch { /* gone */ } } }
  signal('SIGTERM')
  for (let i = 0; i < 40 && s.pids.some(groupAlive); i++) await sleep(250)
  if (s.pids.some(groupAlive)) signal('SIGKILL')
  // Delete only the throwaway folder this run made. Evidence lives elsewhere and stays.
  if (s.root && dirname(s.root) === tmpdir() && basename(s.root).startsWith(ROOT_PREFIX)) rmSync(s.root, { recursive: true, force: true })
  rmSync(STATE_FILE, { force: true })
  if (!quiet) console.log(`stopped run ${s.run}; evidence kept in ${s.evidence}`)
}

const [cmd, ...rest] = process.argv.slice(2)
if (cmd === 'launch') await launch()
else if (cmd === 'doctor') await doctor()
else if (cmd === 'drive') await drive(rest.find((a) => !a.startsWith('--')), rest.includes('--phone'))
else if (cmd === 'stop') await stop()
else die('usage: verify-kownip.mjs launch | doctor | drive <journey> [--phone] | stop')
