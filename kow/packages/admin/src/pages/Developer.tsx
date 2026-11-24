import { useState, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import { DownloadIcon, describeError, Segmented, Surface, Tabs, tabPanelId } from '@kow/shared'
import { useLogStatus } from '../api/diagnostics'
import { usePatchSettings, useSettings } from '../api/hooks'
import { Link } from '../router'
import './pages.css'
import './Developer.css'
import { PageLead } from '../components/PageLead'

/** For the person who runs the server: the way to its API reference, and what helps when something goes wrong. */

function Row({ name, desc, meta, children }: { name: string; desc: string; meta?: string; children?: ReactNode }) {
  return (
    <li className="dev-row">
      <div className="dev-text">
        <span className="dev-name">{name}</span>
        <span className="dev-desc">{desc}</span>
        {meta && <code className="dev-meta">{meta}</code>}
      </div>
      <div className="dev-control">{children}</div>
    </li>
  )
}

/** moss serves its own OpenAPI document, so KOW only links to it. The endpoint does not exist yet, so the buttons wait. */
function ApiRows() {
  return (
    <Row name="OpenAPI specification" desc="Download the spec to generate a client or import it into another tool." meta="GET /openapi.yaml · /openapi.json">
      <span className="dev-needs">Needs kownip <code>/openapi.yaml</code></span>
      <button type="button" className="btn" disabled><DownloadIcon /> YAML</button>
      <button type="button" className="btn" disabled><DownloadIcon /> JSON</button>
      <button type="button" className="btn text" disabled>Copy link</button>
    </Row>
  )
}

const LOG_KEY = 'KOWNIP_SERVER_LOG_LEVEL'
const cap = (word: string) => word.charAt(0).toUpperCase() + word.slice(1)

/** The log level is moss's own setting (`KOWNIP_SERVER_LOG_LEVEL`); this is a shortcut to it for when you are chasing a problem. */
function DiagnosticsRows() {
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const [error, setError] = useState<string>()
  const setting = settingsQ.data?.items.find((s) => s.key === LOG_KEY)
  const options = setting?.options ?? ['debug', 'info', 'warn', 'error']
  const value = String(setting?.value ?? setting?.default ?? 'info')
  return (
    <Row name="Log level" desc="How much moss writes to its log. Debug is detailed and noisy; go back to Info when you are done.">
      {setting && !setting.writable && <span className="dev-needs">kownip does not allow changing this here.</span>}
      {error && <span className="dev-error" role="alert">{error}</span>}
      <Segmented
        label="Log level"
        options={options.map(cap)}
        value={cap(value)}
        disabled={!setting?.writable || patch.isPending}
        onChange={(label) => {
          setError(undefined)
          patch.mutate({ [LOG_KEY]: label.toLowerCase() }, { onError: (err) => setError(`Couldn't change the log level. ${describeError(err, '').message}`) })
        }}
      />
    </Row>
  )
}

const DEBUG_KEY = 'KOWNIP_LOGS_DEBUG_UNTIL'

/** Debug logging for a while: moss stores debug lines until the time is up, then goes back by itself. */
function DebugRows() {
  const status = useLogStatus()
  const patch = usePatchSettings()
  const [error, setError] = useState<string>()
  const until = status.data?.debug_until
  const change = (value: string | null) => {
    setError(undefined)
    patch.mutate({ [DEBUG_KEY]: value }, {
      onSuccess: () => void status.refetch(),
      onError: (err) => setError(`Couldn't change debug logging. ${describeError(err, '').message}`),
    })
  }
  return (
    <>
      <Row
        name="Debug logging"
        desc="Stores debug lines for a limited time, to find a problem. It stops by itself when the time is up."
        meta={until ? `On until ${new Date(until).toLocaleTimeString()}` : 'Off'}
      >
        {error && <span className="dev-error" role="alert">{error}</span>}
        {until ? (
          <button type="button" className="btn" disabled={patch.isPending} onClick={() => change(null)}>Stop</button>
        ) : (
          <>
            <button type="button" className="btn" disabled={patch.isPending} onClick={() => change('1h')}>For 1 hour</button>
            <button type="button" className="btn" disabled={patch.isPending} onClick={() => change('24h')}>For 24 hours</button>
          </>
        )}
      </Row>
      <Row name="Server log" desc="Read the log, find a request by its id, and download the log files.">
        <Link className="btn" to="/logs">Open Logs</Link>
        <Link className="btn" to="/settings?area=logs">Log settings</Link>
      </Row>
    </>
  )
}

const SECTIONS = [
  { id: 'api', title: 'API', about: 'kownip serves its own API reference, so it always matches the version that is running.', rows: <ApiRows /> },
  { id: 'diagnostics', title: 'Diagnostics', about: 'Help for finding out what went wrong.', rows: <><DiagnosticsRows /><DebugRows /></> },
]

export function Developer() {
  const [params, setParams] = useSearchParams()
  const open = SECTIONS.find((s) => s.id === params.get('area')) ?? SECTIONS[0]!
  return (
    <div className="list-page page-head dev-page">
      <div className="title-row"><h1>Developer</h1></div>
      <PageLead id="developer" className="dev-lead" />
      <div className="dev-tabbar">
        <Tabs phoneMenu label="Developer areas" tabs={SECTIONS.map((s) => ({ id: s.id, label: s.title }))} value={open.id} onChange={(id) => setParams({ area: id }, { replace: true })} />
      </div>
      <section key={open.id} className="dev-section" role="tabpanel" id={tabPanelId(open.id)} aria-labelledby={`tab-${open.id}`}>
        <div className="dev-intro"><h2>{open.title}</h2><p>{open.about}</p></div>
        <Surface variant="panel" className="dev-panel"><ul className="dev-rows">{open.rows}</ul></Surface>
      </section>
    </div>
  )
}
