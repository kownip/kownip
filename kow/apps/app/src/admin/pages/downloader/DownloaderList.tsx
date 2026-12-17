import './DownloaderList.css'
import { ChevronIcon, Pill, type PillTone } from '@kow/shared'
import { useDownloaders, type Downloader, type DownloaderSummary } from '../../api/queries/downloader'
import { downloaderPath } from '../../components/navItems'
import { Link } from '../../router'
import { count, rate } from './downloaderModel'
import { kindBesideName } from './flavours'

const STATE: Record<DownloaderSummary['state'], { word: string; tone: PillTone }> = {
  downloading: { word: 'Downloading', tone: 'positive' },
  streaming: { word: 'Streaming', tone: 'positive' },
  idle: { word: 'Idle', tone: 'neutral' },
  paused: { word: 'Paused', tone: 'warning' },
  error: { word: "Can't work", tone: 'negative' },
}

const plural = (n: number, one: string, many: string) => `${count(n)} ${n === 1 ? one : many}`

/** The facts of a row: the speed while bytes move, the queue (download) or the streams (on demand), and the
    connections in use (Usenet). */
export function summaryFacts(s: DownloaderSummary): string[] {
  return [
    s.rate_bytes_per_second > 0 ? rate(s.rate_bytes_per_second) : null,
    s.mode === 'download' ? (s.queue > 0 ? plural(s.queue, 'job in the queue', 'jobs in the queue') : 'Queue empty') : plural(s.streams, 'stream', 'streams'),
    s.connections ? `${s.connections.busy} of ${s.connections.limit} connections in use` : null,
  ].filter((fact): fact is string => fact != null)
}

/** kownip's own downloaders, one row each, with what each does now (asked every 2 seconds while the list shows). A row
    opens the downloader's page. */
export function DownloaderList({ clients }: { clients: Downloader[] }) {
  const summaries = useDownloaders(clients.length > 0).data?.items ?? []
  return (
    <ul className="dlr-list" aria-label="Built-in downloaders">
      {clients.map((client) => {
        const s = summaries.find((x) => x.client_id === client.id)
        const kind = kindBesideName(client)
        const state = !client.enabled ? { word: 'Off', tone: 'neutral' as const } : s ? STATE[s.state] : undefined
        return (
          <li key={client.id} className="dlr-row" data-material="well" data-state={client.enabled ? s?.state : 'off'}>
            <Link className="dlr-row-link" to={downloaderPath(client.id)} aria-label={`Open ${client.name}`}>
              <span className="dlr-row-main">
                <span className="dlr-row-name">{client.name}</span>
                {kind && <span className="dlr-row-kind">{kind}</span>}
              </span>
              <span className="dlr-row-live">
                {state && <Pill tone={state.tone}>{state.word}</Pill>}
                {client.enabled && s && <span className="dlr-row-facts">{summaryFacts(s).join(' · ')}</span>}
              </span>
              <ChevronIcon className="dlr-row-go" aria-hidden="true" />
            </Link>
            {client.enabled && s?.error && <p className="dlr-row-error">{s.error}</p>}
          </li>
        )
      })}
    </ul>
  )
}
