import '../AcquisitionDownloads.css'
import { useState, type FormEvent } from 'react'
import { AddIcon, ApiError, DownloadIcon, Drawer, ErrorPanel, PlayIcon, SkeletonBar, Surface, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { canResume, indexerPause, useIndexers, useResumeIndexer, type Indexer } from '../../api/queries/indexers'
import { clientEngineName, kindInfo, useClientItems, useClients, useFastStart, useDeleteMapping, useMappings, useSaveMapping, type DownloadClient } from '../../api/queries/downloadClients'
import { ClientModal } from '../../components/ClientModal'
import { useNavigate } from '../../router'
import { settingsPath } from '../downloader/settings/settingsLink'
import { IndexerModal } from '../../components/IndexerModal'
import { AddCard, SettingsCard } from '../../components/SettingsCard'
import { byName, gigabytes } from '../acquisitionModel'
import { bytes } from './queueModel'
import { CLIENT_SECRET_UNREADABLE_TEXT, SECRET_UNREADABLE_TEXT } from '../../../queries/releases'

function Loading() {
  return (
    <ul className="acq-cards" aria-label="Loading">
      {[0, 1].map((card) => (
        <li key={card} className="settings-card">
          <SkeletonBar width={120} />
          <SkeletonBar width="80%" />
        </li>
      ))}
    </ul>
  )
}

// --- indexers --------------------------------------------------------------------

/** The indexers as cards. A card opens the editor; a paused one has a Resume action. */
export function IndexersPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const indexersQ = useIndexers()
  const resume = useResumeIndexer()
  const [open, setOpen] = useState<{ indexer?: Indexer } | null>(null)
  if (indexersQ.isPending) return <Loading />
  if (indexersQ.isError && !indexersQ.data) return <ErrorPanel error={indexersQ.error} title="Couldn't load the indexers" onRetry={() => void indexersQ.refetch()} />
  const indexers = byName(indexersQ.data?.items ?? [])
  return (
    <>
      <ul className="acq-cards" aria-label="Indexers">
        {indexers.map((indexer) => {
          const on = indexer.enable_automatic_search || indexer.enable_interactive_search
          const unreadable = indexer.secret_problem === 'secret_unreadable'
          const pause = unreadable ? SECRET_UNREADABLE_TEXT : indexerPause(indexer.status)
          const per = indexer.limit_period === 'hour' ? 'hour' : 'day'
          return (
            <SettingsCard
              key={indexer.id}
              name={indexer.name}
              openLabel={`Edit ${indexer.name}`}
              onOpen={() => setOpen({ indexer })}
              actions={canResume(indexer.status) ? [{
                label: `Resume ${indexer.name}`,
                icon: <PlayIcon />,
                onPress: () => resume.mutate(indexer.id, { onSuccess: () => toast(`Resumed ${indexer.name}.`), onError: (e) => showError(e, "Couldn't resume the indexer") }),
              }] : []}
              status={{
                dot: !on ? 'muted' : pause ? 'warning' : 'active',
                segments: [indexer.kind === 'newznab' ? 'Newznab' : 'Torznab', `Priority ${indexer.priority}`, on ? pause ?? null : 'Off'],
              }}
            >
              <span className="card-chips">
                {indexer.enable_automatic_search && <span className="card-chip"><span className="card-chip-text">Automatic</span></span>}
                {indexer.enable_interactive_search && <span className="card-chip"><span className="card-chip-text">Interactive</span></span>}
                {!indexer.api_key_set && <span className="card-chip"><span className="card-chip-text">No API key</span></span>}
                {indexer.query_limit != null && (
                  <span className="card-chip"><span className="card-chip-text">{indexer.status.queries_used} of {indexer.query_limit} requests this {per}</span></span>
                )}
                {indexer.grab_limit != null && (
                  <span className="card-chip"><span className="card-chip-text">{indexer.status.grabs_used} of {indexer.grab_limit} grabs this {per}</span></span>
                )}
              </span>
              {indexer.status.state === 'failing' && indexer.status.last_error && <span className="acq-card-error">{indexer.status.last_error}</span>}
            </SettingsCard>
          )
        })}
        <AddCard label="Add indexer" icon={<AddIcon />} onPress={() => setOpen({})} />
      </ul>
      {open && (
        <IndexerModal
          key={open.indexer?.id ?? 'new'}
          indexer={open.indexer}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
        />
      )}
    </>
  )
}

// --- download clients --------------------------------------------------------------

/** The fast start store of a built-in Usenet client: its use, or that it is off. */
function FastStartChip({ client }: { client: DownloadClient }) {
  const stats = useFastStart(client.id)
  if (!stats.data) return null
  if (!stats.data.enabled) return <span className="card-chip" data-muted><span className="card-chip-text">Fast start off</span></span>
  return <span className="card-chip"><span className="card-chip-text">Fast start {gigabytes(stats.data.bytes_used)} / {gigabytes(stats.data.bytes_limit)} GB</span></span>
}

/** The download clients as cards, then the remote path mappings. A card's Queue action lists its downloads. */
export function ClientsPanel() {
  const toast = useToast()
  const navigate = useNavigate()
  const clientsQ = useClients()
  const [open, setOpen] = useState<{ client?: DownloadClient } | null>(null)
  const [queue, setQueue] = useState<DownloadClient>()
  if (clientsQ.isPending) return <Loading />
  if (clientsQ.isError && !clientsQ.data) return <ErrorPanel error={clientsQ.error} title="Couldn't load the download clients" onRetry={() => void clientsQ.refetch()} />
  const clients = byName(clientsQ.data?.items ?? [])
  // One editor for kownip's own clients: the Downloader's settings, at the server or at the torrent client.
  const edit = (client: DownloadClient) => {
    if (!kindInfo(client.kind).builtin) return setOpen({ client })
    navigate(client.kind === 'usenet' ? settingsPath('servers', { server: client.id }) : settingsPath('torrent'))
  }
  return (
    <>
      <ul className="acq-cards" aria-label="Clients">
        {clients.map((client) => {
          const info = kindInfo(client.kind)
          const unreadable = client.secret_problem === 'secret_unreadable'
          return (
            <SettingsCard
              key={client.id}
              name={client.name}
              openLabel={`Edit ${client.name}`}
              onOpen={() => edit(client)}
              actions={[{ label: `Queue of ${client.name}`, icon: <DownloadIcon />, onPress: () => setQueue(client) }]}
              status={{
                dot: !client.enabled ? 'muted' : unreadable ? 'warning' : 'active',
                segments: [clientEngineName(client.kind, client.on_demand), `Priority ${client.priority}`, client.enabled ? unreadable ? CLIENT_SECRET_UNREADABLE_TEXT : null : 'Off'],
              }}
            >
              <span className="card-chips">
                <span className="card-chip"><span className="card-chip-text">{info.protocol === 'usenet' ? 'Usenet' : 'Torrents'}</span></span>
                {client.on_demand && <span className="card-chip"><span className="card-chip-text">On demand</span></span>}
                {client.host && <span className="card-chip"><span className="card-chip-text">{client.host}{client.port ? `:${client.port}` : ''}</span></span>}
                {client.kind === 'usenet' && <FastStartChip client={client} />}
              </span>
            </SettingsCard>
          )
        })}
        <AddCard label="Add download client" icon={<AddIcon />} onPress={() => setOpen({})} />
      </ul>
      <MappingsSection />
      {open && (
        <ClientModal
          key={open.client?.id ?? 'new'}
          client={open.client}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
          onNative={({ protocol, onDemand }) => {
            setOpen(null)
            navigate(protocol === 'usenet' ? settingsPath('servers', { server: 'new', demand: onDemand }) : settingsPath('torrent', { demand: onDemand }))
          }}
        />
      )}
      {queue && <QueueModal client={queue} onClose={() => setQueue(undefined)} />}
    </>
  )
}

/** One client's downloads in kownip's category, read live from the client. */
function QueueModal({ client, onClose }: { client: DownloadClient; onClose: () => void }) {
  const itemsQ = useClientItems(client.id)
  const items = itemsQ.data?.items ?? []
  return (
    <Drawer title={`Queue of ${client.name}`} onClose={onClose} variant="modal" className="acq-form-modal">
      {itemsQ.isPending ? (
        <SkeletonBar width="80%" />
      ) : itemsQ.isError ? (
        <ErrorPanel error={itemsQ.error} title="Couldn't read the client" onRetry={() => void itemsQ.refetch()} />
      ) : items.length === 0 ? (
        <EmptyState className="acq-empty">No downloads in the {client.category} category.</EmptyState>
      ) : (
        <ul className="acq-queue" aria-label="Downloads">
          {items.map((item) => (
            <li key={item.id}>
              <strong>{item.title}</strong>
              <span className="acq-queue-line">
                {item.status}{item.seeding ? ', seeding' : ''}
                {item.total_bytes ? ` · ${bytes(item.total_bytes)}` : ''}
                {item.remaining_bytes ? ` · ${bytes(item.remaining_bytes)} left` : ''}
              </span>
              {item.message && <span className="acq-queue-line">{item.message}</span>}
              {item.local_path && <span className="acq-queue-line">{item.local_path}</span>}
            </li>
          ))}
        </ul>
      )}
    </Drawer>
  )
}

/** Remote path mappings: a list with a remove button per row, and a line to add one. */
function MappingsSection() {
  const toast = useToast()
  const showError = useErrorToast()
  const mappingsQ = useMappings()
  const save = useSaveMapping()
  const remove = useDeleteMapping()
  const [host, setHost] = useState('')
  const [remote, setRemote] = useState('')
  const [local, setLocal] = useState('')
  const [error, setError] = useState<string>()
  const mappings = mappingsQ.data?.items ?? []

  const add = (event: FormEvent) => {
    event.preventDefault()
    setError(undefined)
    save.mutate(
      { mapping: { host: host.trim(), remote_path: remote.trim(), local_path: local.trim() } },
      {
        onSuccess: () => { setHost(''); setRemote(''); setLocal(''); toast('Added the mapping.') },
        onError: (e) => setError(e instanceof ApiError ? e.message : 'Could not add the mapping.'),
      },
    )
  }

  return (
    <Surface variant="panel" className="acq-mappings">
      <h2>Remote path mappings</h2>
      <p className="acq-help">When a client runs in another container or on another computer, it reports paths as it sees them. A mapping tells kownip where the same folder is for it.</p>
      {mappings.length > 0 && (
        <ul className="acq-mapping-list" aria-label="Remote path mappings">
          {mappings.map((m) => (
            <li key={m.id}>
              <span><strong>{m.host}</strong> {m.remote_path} → {m.local_path}</span>
              <button
                type="button"
                className="btn text"
                aria-label={`Remove the mapping of ${m.remote_path}`}
                onClick={() => remove.mutate(m.id, { onSuccess: () => toast('Removed the mapping.'), onError: (e) => showError(e, "Couldn't remove the mapping") })}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <form className="acq-mapping-form" onSubmit={add} aria-label="Add a mapping">
        <input aria-label="Host" placeholder="Host" value={host} onChange={(e) => setHost(e.target.value)} />
        <input aria-label="Remote path" placeholder="Remote path" value={remote} onChange={(e) => setRemote(e.target.value)} />
        <input aria-label="Local path" placeholder="Local path" value={local} onChange={(e) => setLocal(e.target.value)} />
        <button className="btn" type="submit" disabled={save.isPending || !host || !remote || !local}>Add</button>
      </form>
      {error && <p className="form-error" role="alert">{error}</p>}
    </Surface>
  )
}
