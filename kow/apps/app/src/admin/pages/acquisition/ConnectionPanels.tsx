import '../AcquisitionDownloads.css'
import { useState, type FormEvent } from 'react'
import { AddIcon, ApiError, DownloadIcon, Drawer, ErrorPanel, PlayIcon, SkeletonBar, Surface, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { canResume, indexerPause, useIndexers, useResumeIndexer, type Indexer } from '../../api/queries/indexers'
import { kindInfo, useClientItems, useClients, useDeleteMapping, useMappings, useSaveMapping, type DownloadClient } from '../../api/queries/downloadClients'
import { isDownloader, type Downloader, type DownloaderMode } from '../../api/queries/downloader'
import { ClientModal } from '../../components/ClientModal'
import { CreateDownloaderModal } from '../downloader/CreateDownloaderModal'
import { DownloaderList } from '../downloader/DownloaderList'
import { IndexerModal } from '../../components/IndexerModal'
import { AddCard, SettingsCard } from '../../components/SettingsCard'
import { byName } from '../acquisitionModel'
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

/** The Clients page: kownip's own downloaders first, a row each that opens its page; then the other programs as cards
    that open their dialog, with the card that adds a client; then the remote path mappings. */
export function ClientsPanel() {
  const toast = useToast()
  const clientsQ = useClients()
  const [open, setOpen] = useState<{ client?: DownloadClient } | null>(null)
  const [making, setMaking] = useState<{ kind: Downloader['kind']; mode: DownloaderMode }>()
  const [queue, setQueue] = useState<DownloadClient>()
  if (clientsQ.isPending) return <Loading />
  if (clientsQ.isError && !clientsQ.data) return <ErrorPanel error={clientsQ.error} title="Couldn't load the download clients" onRetry={() => void clientsQ.refetch()} />
  const all = clientsQ.data?.items ?? []
  const downloaders = byName(all.filter(isDownloader))
  const external = byName(all.filter((c) => !isDownloader(c)))
  const torrent = downloaders.find((c) => c.kind === 'torrent')
  return (
    <div className="dlr-clients">
      {downloaders.length > 0 && (
        <section className="dlr-group" aria-labelledby="clients-builtin">
          <h2 className="dlr-group-title" id="clients-builtin">Built-in downloaders</h2>
          <DownloaderList clients={downloaders} />
        </section>
      )}
      <section className="dlr-group" aria-labelledby="clients-external">
        <h2 className="dlr-group-title" id="clients-external">{external.length > 0 ? 'External clients' : 'Add a client'}</h2>
        <ul className="acq-cards" aria-label="External clients">
          {external.map((client) => {
            const info = kindInfo(client.kind)
            const unreadable = client.secret_problem === 'secret_unreadable'
            return (
              <SettingsCard
                key={client.id}
                name={client.name}
                openLabel={`Edit ${client.name}`}
                onOpen={() => setOpen({ client })}
                actions={[{ label: `Queue of ${client.name}`, icon: <DownloadIcon />, onPress: () => setQueue(client) }]}
                status={{
                  dot: !client.enabled ? 'muted' : unreadable ? 'warning' : 'active',
                  segments: [info.label, `Priority ${client.priority}`, client.enabled ? unreadable ? CLIENT_SECRET_UNREADABLE_TEXT : null : 'Off'],
                }}
              >
                <span className="card-chips">
                  <span className="card-chip"><span className="card-chip-text">{info.protocol === 'usenet' ? 'Usenet' : 'Torrents'}</span></span>
                  {client.host && <span className="card-chip"><span className="card-chip-text">{client.host}{client.port ? `:${client.port}` : ''}</span></span>}
                </span>
              </SettingsCard>
            )
          })}
          <AddCard label="Add download client" icon={<AddIcon />} onPress={() => setOpen({})} />
        </ul>
      </section>
      <MappingsSection />
      {open && (
        <ClientModal
          key={open.client?.id ?? 'new'}
          client={open.client}
          torrentTaken={torrent?.name}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
          onNative={({ protocol, onDemand }) => { setOpen(null); setMaking({ kind: protocol, mode: onDemand ? 'on_demand' : 'download' }) }}
        />
      )}
      {making && <CreateDownloaderModal kind={making.kind} mode={making.mode} clients={all} onClose={() => setMaking(undefined)} />}
      {queue && <QueueModal client={queue} onClose={() => setQueue(undefined)} />}
    </div>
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
