import { EmptyState, Pill } from '@kow/shared'
import '../../components/SettingsCard.css'
import type { UsenetServer, UsenetSnapshot } from '../../api/queries/downloader'
import { Link } from '../../router'
import { bytes, shortDate } from '../acquisition/queueModel'
import { SERVER_STATE, connectionsText, count, rate, sharedAccounts } from './downloaderModel'

/** One card for each Usenet server: how it is doing now, how many of its connections work, and what it has delivered
    since kownip started. A server that cannot connect says why, in words, with a way to ask again. */
export function ConnectionsTab({ usenet: u, onRetry, retrying }: { usenet: UsenetSnapshot; onRetry: () => void; retrying: boolean }) {
  if (u.servers.length === 0) {
    return (
      <EmptyState className="acq-empty dlr-empty" fill={false}>
        No Usenet server is set up. Add one under <Link to="/download/clients">Clients</Link>.
      </EmptyState>
    )
  }
  const shared = sharedAccounts(u.servers.map((s) => ({ ...s, connections: s.connections.limit })))
  return (
    <>
      <ul className="dlr-servers" aria-label="Usenet servers">
        {u.servers.map((server) => <ServerCard key={server.key} server={server} onRetry={onRetry} retrying={retrying} />)}
      </ul>
      {shared.length > 0 && (
        <ul className="dlr-shared" aria-label="Connections shared by one account">
          {shared.map((line) => <li key={line.key}>{line.text}</li>)}
        </ul>
      )}
    </>
  )
}

function ServerCard({ server: s, onRetry, retrying }: { server: UsenetServer; onRetry: () => void; retrying: boolean }) {
  const state = SERVER_STATE[s.state]
  const { open, busy, connecting, limit } = s.connections
  const off = s.state === 'disabled'
  return (
    <li className="dlr-server" data-state={s.state}>
      <div className="dlr-server-head">
        <h3 className="dlr-server-name">{s.name}</h3>
        <Pill tone={state.tone}>{state.word}</Pill>
      </div>
      <p className="dlr-server-addr">{s.host}:{s.port}</p>
      <span className="card-chips">
        <span className="card-chip" data-muted={s.tls ? undefined : ''}><span className="card-chip-text">{s.tls ? 'TLS' : 'Not encrypted'}</span></span>
        <span className="card-chip"><span className="card-chip-text">{s.backup ? 'Backup' : `Priority ${s.priority}`}</span></span>
      </span>

      {off ? (
        <p className="dlr-server-off">This server is switched off. Turn it on under <Link to="/download/clients">Clients</Link>.</p>
      ) : (
        <>
          <div className="dlr-conn">
            <p className="dlr-conn-text">
              <strong>{connectionsText(s.connections)}</strong>
              {connecting > 0 && <span className="dlr-faint"> · {connecting} connecting</span>}
            </p>
            <span
              className="dlr-meter"
              role="meter"
              aria-label={`${s.name} connections in use`}
              aria-valuemin={0}
              aria-valuemax={limit}
              aria-valuenow={Math.min(busy, limit)}
            >
              <span className="dlr-meter-open" style={{ width: `${limit > 0 ? Math.min(100, (open / limit) * 100) : 0}%` }} />
              <span className="dlr-meter-busy" style={{ width: `${limit > 0 ? Math.min(100, (busy / limit) * 100) : 0}%` }} />
            </span>
          </div>

          <dl className="dlr-stats">
            <div><dt>Speed</dt><dd>{rate(s.rate_bytes_per_second)}</dd></div>
            <div>
              <dt>Articles</dt>
              <dd>
                {count(s.articles.ok)}
                <span className={s.articles.missing > 0 || s.articles.failed > 0 ? 'dlr-sub tone-warning' : 'dlr-sub'}>
                  {s.articles.missing > 0 || s.articles.failed > 0
                    ? [s.articles.missing > 0 && `${count(s.articles.missing)} missing`, s.articles.failed > 0 && `${count(s.articles.failed)} failed`].filter(Boolean).join(' · ')
                    : 'none missing'}
                </span>
              </dd>
            </div>
            <div><dt>Downloaded</dt><dd>{bytes(s.bytes)}</dd></div>
          </dl>
        </>
      )}

      {s.error && (
        <div className="dlr-server-error" role="alert">
          <p>{s.error}</p>
          <div className="dlr-server-error-row">
            {s.error_at && <span className="dlr-faint">{shortDate(s.error_at)}</span>}
            <button type="button" className="btn" disabled={retrying} onClick={onRetry}>Try again</button>
          </div>
        </div>
      )}
    </li>
  )
}
