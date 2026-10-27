import { useEffect, useMemo, useState } from 'react'
import type { Job, Library } from '../api/client'
import { useJobs, useLatestScans, useLibraries } from '../api/hooks'
import { ChevronIcon } from '../components/icons'
import { Menu } from '../components/Menu'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { mockMessage, useToast } from '../hooks/useToast'
import { FailedFilesPanel, JobsPanel, ErrorIcon, RunPill } from './LibraryPanels'
import {
  formatInterval,
  hm,
  hms,
  isScanResult,
  lastFinishedScan,
  runningJob,
  statusOf,
  stripBars,
  when,
  type StatusKind,
} from './librariesModel'
import './pages.css'
import './Libraries.css'

const SHORTCUTS = 'Press / to search. Press Escape to close a menu or leave the search field.'

type TabId = 'all' | StatusKind
const TABS: [TabId, string][] = [
  ['all', 'All'],
  ['running', 'Running'],
  ['failed', 'Failed files'],
  ['new', 'Not scanned'],
]

function useNow(everyMs = 30000) {
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), everyMs)
    return () => clearInterval(t)
  }, [everyMs])
  return now
}

const Dash = () => <span className="dash" aria-label="none">—</span>

function StatusPill({ kind, job }: { kind: StatusKind; job: Job | undefined }) {
  if (kind === 'running') return <RunPill>{job?.kind === 'metadata' ? 'Matching metadata' : 'Scanning'}</RunPill>
  if (kind === 'new') {
    return (
      <span className="pill">
        <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" /></svg>
        Not scanned yet
      </span>
    )
  }
  if (kind === 'failed') {
    return (
      <span className="pill neg">
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor" /></svg>
        Failed files
      </span>
    )
  }
  return (
    <span className="pill">
      <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
      Scanned
    </span>
  )
}

const sign = (n: number, p: '+' | '-') => (n === 0 ? '0' : `${p === '-' ? '−' : '+'}${n.toLocaleString('en-GB')}`)
const kindLabel = (k: Library['kind']) => (k === 'movies' ? 'Movies' : 'Series')
const NB = ' '

interface Row {
  lib: Library
  kind: StatusKind
  running: Job | undefined
  scan: Job | undefined
}

function Strip({ lib, jobs, now }: { lib: Library; jobs: Job[]; now: Date }) {
  const bars = stripBars(lib.id, jobs, now)
  return (
    <span className="strip" role="img" aria-label={`Jobs in the last 12 hours for ${lib.name}`}>
      {bars.map((b, i) => (
        <b key={i} className={b.kind === 'scan' ? '' : b.kind} style={{ left: `${b.left.toFixed(2)}%`, width: `${b.width.toFixed(2)}%` }} title={b.label} />
      ))}
      <u style={{ left: '100%' }} title={`Now ${hm(now)}`} />
    </span>
  )
}

function Axis({ now }: { now: Date }) {
  const at = (h: number) => hm(new Date(now.getTime() - h * 36e5))
  return (
    <span className="axis">
      <span>{at(12)}</span>
      <span>{at(6)}</span>
      <span>{at(0)}</span>
    </span>
  )
}

const COLS = (
  <colgroup>
    <col className="c-name" /><col className="c-every" /><col className="c-last" /><col className="c-add" />
    <col className="c-rem" /><col className="c-fail" /><col className="c-strip" /><col className="c-state" /><col className="c-act" />
  </colgroup>
)

function Head({ now }: { now: Date }) {
  return (
    <thead>
      <tr>
        <th>Library</th>
        <th className="c-every">Every</th>
        <th>Last scan</th>
        <th className="n">Added</th>
        <th className="n c-rem">Removed</th>
        <th className="n">Failed</th>
        <th><Axis now={now} /></th>
        <th>State</th>
        <th><span className="sr">Actions</span></th>
      </tr>
    </thead>
  )
}

export function Libraries() {
  const toast = useToast()
  const { query } = useGlobalSearch()
  const now = useNow()
  const libsQ = useLibraries()
  const jobsQ = useJobs()
  const libs = useMemo(() => libsQ.data?.items ?? [], [libsQ.data])
  const jobs = useMemo(() => jobsQ.data?.items ?? [], [jobsQ.data])
  const scansQ = useLatestScans(libs.map((l) => l.id))
  const [tab, setTab] = useState<TabId>('all')
  const [picked, setPicked] = useState<string | undefined>()

  const rows: Row[] = libs.map((lib, i) => {
    const scan = lastFinishedScan(lib.id, scansQ[i]?.data, jobs)
    return { lib, kind: statusOf(lib, jobs, scan), running: runningJob(lib.id, jobs), scan }
  })
  const selected = rows.find((r) => r.lib.id === picked) ?? rows.find((r) => r.kind === 'failed') ?? rows[0]
  const q = query.trim().toLowerCase()
  const inTab = (r: Row) => tab === 'all' || r.kind === tab
  const shown = rows.filter(inTab).filter((r) => !q || `${r.lib.name} ${r.lib.root_path}`.toLowerCase().includes(q))

  const loading = libsQ.isPending
  const failed = libsQ.isError && !libsQ.data
  const stale = libsQ.isError && !!libsQ.data
  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })
  const retry = () => { void libsQ.refetch(); void jobsQ.refetch() }
  const lastGood = libsQ.dataUpdatedAt ? new Date(libsQ.dataUpdatedAt) : undefined
  const count = (t: TabId) => rows.filter((r) => t === 'all' || r.kind === t).length

  return (
    <div className="libs">
      <div className="title-row">
        <h1>Libraries</h1>
        <div className="stamp-group">
          <Menu
            label="Actions"
            triggerClassName="btn primary"
            phoneAlign="start"
            items={[
              mock('Scan all libraries'),
              mock('Refresh metadata'),
              mock('Clear cache'),
              'separator',
              { label: 'Keyboard shortcuts', onSelect: () => toast(SHORTCUTS) },
            ]}
          >
            Actions
            <ChevronIcon />
          </Menu>
        </div>
      </div>

      {stale && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>
            Can't reach moss.{lastGood ? ` Last success ${hms(lastGood)}.` : ''} Showing that data, which is now stale.
          </span>
          <button className="btn" type="button" onClick={retry}>Retry</button>
        </div>
      )}

      <div className="tabs" role="tablist" aria-label="Libraries by state">
        {TABS.map(([id, label]) => (
          <button key={id} role="tab" type="button" aria-selected={tab === id} onClick={() => setTab(id)}>
            {label}
            <span className="n">{loading || failed ? '—' : count(id)}</span>
          </button>
        ))}
      </div>

      <div className="toolbar">
        {!loading && !failed && (
          <span className="legend">
            <span><i style={{ background: 'var(--scan)' }} />Scan</span>
            <span><i style={{ background: 'var(--fail)' }} />Scan with failed files</span>
            <span><i style={{ background: 'var(--meta)' }} />Metadata</span>
          </span>
        )}
        <span className="count">{loading || failed ? '' : `${shown.length} ${shown.length === 1 ? 'library' : 'libraries'}`}</span>
      </div>

      <section aria-label="Libraries">
        {loading ? (
          <table>
            {COLS}
            <Head now={now} />
            <tbody>
              {[0, 1, 2].map((i) => (
                <tr key={i}>
                  {['name', 'every', 'last', 'add', 'rem', 'c-fail-n', 'strip-c', 'state'].map((c) => (
                    <td key={c} className={c}><span className="sk" style={{ width: c === 'strip-c' ? '90%' : '65%' }} /></td>
                  ))}
                  <td className="act" />
                </tr>
              ))}
            </tbody>
          </table>
        ) : failed ? (
          <>
            <table>{COLS}<Head now={now} /></table>
            <div className="err" role="alert">
              <ErrorIcon />
              <span>Couldn't load libraries. Is moss running?</span>
              <button className="btn text" type="button" onClick={retry}>Retry</button>
            </div>
          </>
        ) : rows.length === 0 ? (
          <>
            <table>{COLS}<Head now={now} /></table>
            <div className="empty" role="status">
              moss reports no libraries.
              <button className="btn" type="button" onClick={retry}>Refresh</button>
            </div>
          </>
        ) : (
          <>
            <table>
              {COLS}
              <Head now={now} />
              <tbody>
                {shown.map(({ lib, kind, running, scan }) => {
                  const r = scan?.result
                  const sc = isScanResult(r) ? r : undefined
                  const nf = sc ? sc.failed.length : undefined
                  const meta = [
                    kindLabel(lib.kind),
                    lib.scan_interval_s > 0 ? `every${NB}${formatInterval(lib.scan_interval_s)}` : `manual${NB}scans`,
                    lib.last_scan_at ? when(lib.last_scan_at, now).replace(' ', NB) : `not${NB}scanned`,
                  ].join(' · ')
                  const isSel = lib.id === selected?.lib.id
                  return (
                    <tr key={lib.id} data-selected={isSel ? '' : undefined}>
                      <td className="name">
                        <button type="button" className="nm" aria-pressed={isSel} onClick={() => setPicked(lib.id)}>{lib.name}</button>
                        <span className="p mono" title={lib.root_path}>{lib.root_path}</span>
                        <span className="meta2">
                          {meta}
                          {sc && <><br />{sc.added} added · {sc.removed} removed · {nf} failed</>}
                          <span className="mono">{lib.root_path}</span>
                        </span>
                      </td>
                      <td className="every dim">{formatInterval(lib.scan_interval_s)}</td>
                      <td className="last dim" title={lib.last_scan_at}>{lib.last_scan_at ? when(lib.last_scan_at, now) : <Dash />}</td>
                      <td className="n add dim">{sc ? sign(sc.added, '+') : <Dash />}</td>
                      <td className="n rem c-rem dim">{sc ? sign(sc.removed, '-') : <Dash />}</td>
                      <td className="n c-fail-n key">{sc ? nf : <Dash />}</td>
                      <td className="strip-c"><Strip lib={lib} jobs={jobs} now={now} /></td>
                      <td className="state"><StatusPill kind={kind} job={running} /></td>
                      <td className="act">
                        {nf ? <button type="button" onClick={() => setPicked(lib.id)}>View failed files</button> : null}
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
            {shown.length === 0 && (
              <div className="empty" role="status">No library matches{q ? ` “${query.trim()}”` : ' this view'}.</div>
            )}
          </>
        )}
      </section>

      <div className={`lower${loading || failed || rows.length === 0 ? ' ragged' : ''}`}>
        <FailedFilesPanel
          library={failed || rows.length === 0 ? undefined : selected?.lib}
          scan={selected?.scan}
          loading={loading}
          now={now}
        />
        <JobsPanel
          jobs={jobsQ.data ? jobs : undefined}
          libs={libs}
          loading={jobsQ.isPending}
          failed={jobsQ.isError}
          quiet={failed}
          onRetry={retry}
          now={now}
        />
      </div>
    </div>
  )
}
