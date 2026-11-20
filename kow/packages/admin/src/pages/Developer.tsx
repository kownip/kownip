import { useState, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import { DownloadIcon, Segmented, Surface, Tabs, tabPanelId } from '@kow/shared'
import { usePatchSettings, useSettings } from '../api/hooks'
import './pages.css'
import './Developer.css'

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
          patch.mutate({ [LOG_KEY]: label.toLowerCase() }, { onError: () => setError('kownip refused the change.') })
        }}
      />
    </Row>
  )
}

const SECTIONS = [
  { id: 'api', title: 'API', about: 'kownip serves its own API reference, so it always matches the version that is running.', rows: <ApiRows /> },
  { id: 'diagnostics', title: 'Diagnostics', about: 'Help for finding out what went wrong.', rows: <DiagnosticsRows /> },
]

export function Developer() {
  const [params, setParams] = useSearchParams()
  const open = SECTIONS.find((s) => s.id === params.get('area')) ?? SECTIONS[0]!
  return (
    <div className="list-page page-head dev-page">
      <div className="title-row"><h1>Developer</h1></div>
      <p className="dev-lead">Tools for the person who runs this server.</p>
      <div className="dev-tabbar">
        <Tabs label="Developer areas" tabs={SECTIONS.map((s) => ({ id: s.id, label: s.title }))} value={open.id} onChange={(id) => setParams({ area: id }, { replace: true })} />
      </div>
      <section key={open.id} className="dev-section" role="tabpanel" id={tabPanelId(open.id)} aria-labelledby={`tab-${open.id}`}>
        <div className="dev-intro"><h2>{open.title}</h2><p>{open.about}</p></div>
        <Surface variant="panel" className="dev-panel"><ul className="dev-rows">{open.rows}</ul></Surface>
      </section>
    </div>
  )
}
