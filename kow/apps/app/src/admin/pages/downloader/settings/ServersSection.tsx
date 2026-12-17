import { useContext, useState } from 'react'
import { AddIcon, ApiError, EmptyState, Pill } from '@kow/shared'
import { kindInfo, useTestClient, type DownloadClient, type DownloadClientTestResult } from '../../../api/queries/downloadClients'
import type { UsenetServer, UsenetSnapshot } from '../../../api/queries/downloader'
import { FormGroup, FormNotice } from '../../../components/ModalForm'
import { TestNotice } from '../../../components/clientWrites'
import { SERVER_STATE, connectionsText, sharedAccounts } from '../downloaderModel'
import { InFooter, SectionContext } from './SectionFooter'
import { ServerEditor } from './ServerEditor'
import { connectionsOf, serverLikeInput } from './serverModel'

/** The built-in Usenet clients, in the order kownip asks them. */
export const usenetServers = (clients: readonly DownloadClient[]) =>
  clients.filter((c) => c.kind === 'usenet').toSorted((a, b) => a.priority - b.priority || a.name.localeCompare(b.name))

/** The servers kownip downloads from, and the form of one. `server` is the client the form is for (`new`: a new one). */
export function ServersSection({ clients, usenet, server, demand, onEdit }: {
  clients: readonly DownloadClient[]
  usenet: UsenetSnapshot | null | undefined
  server: string | null
  demand: boolean
  onEdit: (id: string | null) => void
}) {
  const servers = usenetServers(clients)
  const editing = server === 'new' ? 'new' : servers.find((s) => s.id === server)
  if (editing) {
    return <ServerEditor key={server} client={editing === 'new' ? undefined : editing} demand={demand} onBack={() => onEdit(null)} />
  }
  return <ServerList servers={servers} usenet={usenet} onEdit={onEdit} />
}

function ServerList({ servers, usenet, onEdit }: { servers: DownloadClient[]; usenet: UsenetSnapshot | null | undefined; onEdit: (id: string | null) => void }) {
  const { close } = useContext(SectionContext)
  const live = (client: DownloadClient) => usenet?.servers.find((s) => s.client_ids.includes(client.id))
  const shared = sharedAccounts(servers.filter((c) => c.enabled).map((c) => ({ name: c.name, host: c.host, username: c.username, connections: connectionsOf(c) })))
  return (
    <FormGroup title="Servers" lead="The Usenet providers kownip downloads from. It asks them in the order of their priority." columns={1}>
      {servers.length === 0 && <EmptyState className="acq-empty dlr-empty" fill={false}>No Usenet server is set up. Add your provider to start downloading.</EmptyState>}
      <ul className="dlr-set-list" aria-label="Servers">
        {servers.map((client) => <ServerRow key={client.id} client={client} live={live(client)} onEdit={() => onEdit(client.id)} />)}
        <li>
          <button type="button" className="dlr-set-add" onClick={() => onEdit('new')}><AddIcon />Add server</button>
        </li>
      </ul>
      <InFooter><button type="button" className="btn" onClick={close}>Close</button></InFooter>
      {shared.length > 0 && (
        <ul className="dlr-shared" aria-label="Connections shared by one account">
          {shared.map((line) => <li key={line.key}>{line.text}</li>)}
        </ul>
      )}
    </FormGroup>
  )
}

function ServerRow({ client, live, onEdit }: { client: DownloadClient; live: UsenetServer | undefined; onEdit: () => void }) {
  const test = useTestClient()
  const [result, setResult] = useState<DownloadClientTestResult | string>()
  const state = client.enabled ? live && SERVER_STATE[live.state] : SERVER_STATE.disabled
  const parts = [
    `${client.host}${client.port ? `:${client.port}` : ''}`,
    client.use_tls ? 'TLS' : 'Not encrypted',
    live && client.enabled ? connectionsText(live.connections) : `${connectionsOf(client)} connections`,
    `Priority ${client.priority}`,
    client.on_demand ? 'On demand' : null,
  ].filter(Boolean)
  const run = () => {
    setResult(undefined)
    test.mutate({ ...serverLikeInput(client), id: client.id }, {
      onSuccess: setResult,
      onError: (e) => setResult(e instanceof ApiError ? e.message : 'Could not test the server.'),
    })
  }
  return (
    <li className="dlr-set-row" data-material="well" data-state={live?.state ?? (client.enabled ? undefined : 'disabled')}>
      <button type="button" className="dlr-set-open" aria-label={`Edit ${client.name}`} onClick={onEdit}>
        <span className="dlr-set-line">
          <span className="dlr-set-name">{client.name}</span>
          {state && <Pill tone={state.tone}>{state.word}</Pill>}
        </span>
        <span className="dlr-set-meta">{parts.join(' · ')}</span>
      </button>
      <button type="button" className="btn" disabled={test.isPending} aria-label={`Test ${client.name}`} onClick={run}>{test.isPending ? 'Testing…' : 'Test'}</button>
      {result && (
        <div className="dlr-set-result">
          {typeof result === 'string' ? <FormNotice tone="negative">{result}</FormNotice> : <TestNotice result={result} builtin />}
        </div>
      )}
    </li>
  )
}

/** Whether a client is one of kownip's own Usenet servers. */
export const isServer = (client: DownloadClient) => client.kind === 'usenet' && kindInfo(client.kind).builtin
