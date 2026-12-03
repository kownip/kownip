/* The panels of the Requests, Releases and Download pages: indexers, download clients (with remote path mappings
   and each client's queue), release search, the download queue, history and blocklist, the requests and the
   request settings. The rules that judge a release (profiles, formats, sizes) are in ReleaseSettings. */
import { useState, type FormEvent } from 'react'
import { AddIcon, ApiError, ConfirmDialog, DownloadIcon, Drawer, ErrorPanel, InfoIcon, PlayIcon, SearchIcon, Segmented, Select, SkeletonBar, Surface, Switch, TextInput, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { Link } from '../router'
import {
  canResume, clientEngineName, indexerPause, kindInfo, useActOnRequest, useHistory, useLibraryProfiles, useQueue, useRemoveGrab, useRetryGrabImport, useSetLibraryProfile, useBlocklist, useCancelRequest, useClientItems, useClients, useDeleteBlocked, useFastStart, useDeleteMapping,
  useGrab, useGrabById, useIndexers, useRequestGrabs, useMappings, useRequests, useResumeIndexer, useSaveMapping, useSearchReleases,
  type DownloadClient, type FoundRelease, type Grab, type Indexer, type QueueEntry, type ReleaseSearchInput, type RequestAction, type TitleRequest,
} from '../api/acquisition'
import { useLibraries, usePatchSettings, useSettings } from '../api/hooks'
import { useQualityProfiles } from '../api/quality'
import { ClientModal } from '../components/ClientModal'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { IndexerModal } from '../components/IndexerModal'
import { AddCard, SettingsCard } from '../components/SettingsCard'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { episodesLine, PROVIDER_WAIT_STEP } from '../../title/acquisition'
import { DOWNLOAD_PATH, requestDownloadsPath } from '../components/navItems'
import { byName, gigabytes } from './acquisitionModel'
import { settingsKey } from './settingsModel'
import './AcquisitionDownloads.css'

const SEARCH_TABLE = localStorageTablePrefs('kow.admin.acquisition.search.table')
const QUEUE_TABLE = localStorageTablePrefs('kow.admin.download.queue.table')
const HISTORY_TABLE = localStorageTablePrefs('kow.admin.download.history.table')
const BLOCKED_TABLE = localStorageTablePrefs('kow.admin.acquisition.blocklist.table')
const WAITING_TABLE = localStorageTablePrefs('kow.admin.requests.waiting.table')
const REQUESTS_TABLE = localStorageTablePrefs('kow.admin.requests.all.table')

/** `1.4 GB`, `700 MB`; empty when unknown. */
export function bytes(n?: number | null): string {
  if (n == null) return ''
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let value = n
  let unit = 0
  while (value >= 1000 && unit < units.length - 1) { value /= 1000; unit++ }
  return `${value >= 100 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`
}

const when = (iso?: string | null) => (iso ? new Date(iso).toLocaleString() : '')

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
          const pause = indexerPause(indexer.status)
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
  const on = client.fast_start ?? true
  const stats = useFastStart(on ? client.id : undefined)
  if (!on) return <span className="card-chip" data-muted><span className="card-chip-text">Fast start off</span></span>
  if (!stats.data) return null
  return <span className="card-chip"><span className="card-chip-text">Fast start {gigabytes(stats.data.bytes_used)} / {gigabytes(stats.data.bytes_limit)} GB</span></span>
}

/** The download clients as cards, then the remote path mappings. A card's Queue action lists its downloads. */
export function ClientsPanel() {
  const toast = useToast()
  const clientsQ = useClients()
  const [open, setOpen] = useState<{ client?: DownloadClient } | null>(null)
  const [queue, setQueue] = useState<DownloadClient>()
  if (clientsQ.isPending) return <Loading />
  if (clientsQ.isError && !clientsQ.data) return <ErrorPanel error={clientsQ.error} title="Couldn't load the download clients" onRetry={() => void clientsQ.refetch()} />
  const clients = byName(clientsQ.data?.items ?? [])
  return (
    <>
      <ul className="acq-cards" aria-label="Download Clients">
        {clients.map((client) => {
          const info = kindInfo(client.kind)
          return (
            <SettingsCard
              key={client.id}
              name={client.name}
              openLabel={`Edit ${client.name}`}
              onOpen={() => setOpen({ client })}
              actions={[{ label: `Queue of ${client.name}`, icon: <DownloadIcon />, onPress: () => setQueue(client) }]}
              status={{
                dot: client.enabled ? 'active' : 'muted',
                segments: [clientEngineName(client.kind, client.on_demand), `Priority ${client.priority}`, client.enabled ? null : 'Off'],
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

// --- release search ---------------------------------------------------------------

type SearchColumn = 'title' | 'indexer' | 'quality' | 'size' | 'age' | 'peers' | 'score' | 'verdict' | 'grab'

/** Search every indexer enabled for interactive search, see each release with its verdict, and grab one. */
export function SearchPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const profilesQ = useQualityProfiles()
  const search = useSearchReleases()
  const grab = useGrab()
  const prefs = useTablePrefs(SEARCH_TABLE, [])
  const profiles = byName(profilesQ.data?.items ?? [])
  const [kind, setKind] = useState<ReleaseSearchInput['kind']>('movie')
  const [title, setTitle] = useState('')
  const [year, setYear] = useState('')
  const [season, setSeason] = useState('')
  const [episode, setEpisode] = useState('')
  const [imdb, setImdb] = useState('')
  const [profile, setProfile] = useState('')
  const [error, setError] = useState<string>()
  const profileId = profile || profiles[0]?.id || ''
  const result = search.data

  const run = (event?: FormEvent, refresh = false) => {
    event?.preventDefault()
    setError(undefined)
    const input: ReleaseSearchInput = {
      kind,
      refresh,
      profile_id: profileId,
      anime: false,
      title: title.trim(),
      ...(year ? { year: Number(year) } : {}),
      ...(imdb.trim() ? { imdb_id: imdb.trim() } : {}),
      ...(kind === 'episode' && season ? { season: Number(season) } : {}),
      ...(kind === 'episode' && episode ? { episode: Number(episode) } : {}),
    }
    search.mutate(input, { onError: (e) => setError(e instanceof ApiError ? e.message : 'The search failed.') })
  }

  const send = (release: FoundRelease) =>
    grab.mutate(
      {
        indexer_id: release.indexer_id,
        title: release.title,
        guid: release.guid,
        protocol: release.protocol,
        ...(release.download_url ? { download_url: release.download_url } : {}),
        ...(release.magnet_url ? { magnet_url: release.magnet_url } : {}),
        ...(release.info_hash ? { info_hash: release.info_hash } : {}),
        ...(release.size != null ? { size: release.size } : {}),
        quality: release.quality,
      },
      { onSuccess: (made) => toast(`Sent ${made.release_title} to ${made.client_name}.`), onError: (e) => (e instanceof ApiError && e.code === 'grab_exists' ? toast('This release is already being downloaded.') : showError(e, "Couldn't grab the release")) },
    )

  const columns: DataTableColumn<FoundRelease, SearchColumn>[] = [
    { id: 'title', header: 'Release', render: (r) => r.title, sortValue: (r) => r.title, defaultWidth: 420 },
    { id: 'indexer', header: 'Indexer', render: (r) => r.indexer_name, sortValue: (r) => r.indexer_name },
    { id: 'quality', header: 'Quality', render: (r) => r.quality, sortValue: (r) => r.quality },
    { id: 'size', header: 'Size', numeric: true, render: (r) => bytes(r.size), sortValue: (r) => r.size ?? 0 },
    { id: 'age', header: 'Age', numeric: true, render: (r) => (r.age_minutes != null ? `${Math.round(r.age_minutes / 1440)} d` : ''), sortValue: (r) => r.age_minutes ?? 0 },
    { id: 'peers', header: 'Seeders', numeric: true, render: (r) => (r.seeders != null ? String(r.seeders) : ''), sortValue: (r) => r.seeders ?? -1 },
    { id: 'score', header: 'Score', numeric: true, render: (r) => String(r.score), sortValue: (r) => r.score },
    {
      id: 'verdict',
      header: 'Verdict',
      render: (r) => (r.accepted ? `Rank ${r.rank}` : r.rejections.map((x) => x.text).join(' ')),
      cellTitle: (r) => (r.accepted ? undefined : r.rejections.map((x) => x.code).join(', ')),
      sortValue: (r) => (r.rank ?? 10_000),
      defaultWidth: 280,
    },
    {
      id: 'grab',
      header: 'Grab',
      headerHidden: true,
      render: (r) => (
        <button type="button" className="btn text" disabled={grab.isPending} onClick={() => send(r)} aria-label={`Grab ${r.title}`}>
          Grab
        </button>
      ),
    },
  ]

  return (
    <div className="acq-search">
      <Surface variant="panel" className="acq-search-panel">
        <form className="acq-search-form" onSubmit={run} aria-label="Search for releases">
          <div className="acq-search-top">
            <Segmented
              label="Kind"
              options={['movie', 'episode', 'text']}
              labels={{ movie: 'Film', episode: 'Episode', text: 'Text' }}
              value={kind}
              onChange={(v) => setKind(v as ReleaseSearchInput['kind'])}
            />
            <Select
              name="Quality profile"
              value={profiles.find((p) => p.id === profileId)?.name ?? 'None'}
              items={profiles.map((p) => ({ label: p.name, checked: p.id === profileId, onSelect: () => setProfile(p.id) }))}
            />
          </div>
          <div className="acq-search-row">
            <div className="acq-search-query">
              <SearchIcon />
              <TextInput aria-label="Title" placeholder={kind === 'text' ? 'Search text' : 'Title'} value={title} onChange={(e) => setTitle(e.target.value)} />
            </div>
            {kind === 'movie' && <TextInput className="acq-search-short" aria-label="Year" placeholder="Year" inputMode="numeric" value={year} onChange={(e) => setYear(e.target.value)} />}
            {kind === 'episode' && (
              <>
                <TextInput className="acq-search-short" aria-label="Season" placeholder="Season" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} />
                <TextInput className="acq-search-short" aria-label="Episode" placeholder="Episode" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} />
              </>
            )}
            {kind !== 'text' && <TextInput className="acq-search-id" aria-label="IMDb id" placeholder="IMDb id" value={imdb} onChange={(e) => setImdb(e.target.value)} />}
            <button className="btn primary acq-search-go" type="submit" disabled={search.isPending || !profileId || (!title.trim() && !imdb.trim())}>
              {search.isPending ? 'Searching…' : 'Search'}
            </button>
          </div>
        </form>
        {profiles.length === 0 && !profilesQ.isPending && (
          <p className="acq-search-note">
            <InfoIcon />
            <span>Add a quality profile first: it decides which releases are accepted.</span>
            <Link to="/releases/profiles">Open Profiles</Link>
          </p>
        )}
      </Surface>
      {error && <p className="form-error" role="alert">{error}</p>}
      {result && (
        <>
          <p className="acq-help" role="status">
            {result.indexers_asked === 0
              ? 'No indexer is enabled for interactive search.'
              : `${result.releases.filter((r) => r.accepted).length} accepted of ${result.releases.length} releases from ${result.indexers_asked} indexers.`}
          </p>
          {result.indexer_errors.map((e) => (
            <p key={e.indexer_id} className="form-error" role="alert">{e.indexer_name}: {e.message}</p>
          ))}
          {result.indexers_skipped.map((s) => (
            <p key={s.indexer_id} className="acq-help">
              {s.indexer_name} was not asked: {s.message}{s.until ? `, until ${when(s.until)}` : ''}.
            </p>
          ))}
          {result.indexers_cached.length > 0 && (
            <p className="acq-help acq-cached">
              <span>
                Saved results from {result.indexers_cached.map((c) => `${c.indexer_name} (${when(c.fetched_at)})`).join(', ')}.
              </span>
              <button type="button" className="btn text" disabled={search.isPending} onClick={() => run(undefined, true)}>Ask again</button>
            </p>
          )}
          {result.releases.length > 0 && (
            <DataTable
              rows={result.releases}
              columns={columns}
              rowKey={(r) => `${r.indexer_id}:${r.guid}`}
              label="Releases"
              prefs={prefs}
              pageSize={50}
              rowClassName={(r) => (r.accepted ? undefined : 'acq-refused')}
            />
          )}
        </>
      )}
    </div>
  )
}

// --- download: queue, history, blocklist -------------------------------------------------

/** `1 h 5 min`, `4 min`, `30 s`; empty when unknown. */
export function duration(seconds?: number | null): string {
  if (seconds == null) return ''
  if (seconds < 60) return `${Math.round(seconds)} s`
  const minutes = Math.round(seconds / 60)
  if (minutes < 60) return `${minutes} min`
  const hours = Math.floor(minutes / 60)
  return minutes % 60 ? `${hours} h ${minutes % 60} min` : `${hours} h`
}

type QueueRow = QueueEntry
type QueueLive = NonNullable<QueueEntry['live']>

/** True while the built-in Usenet engine waits for its provider; `eta_seconds` is the time to the next try. */
export const providerWait = (live: QueueLive | null | undefined): boolean => live?.status === 'checking' && live.step === PROVIDER_WAIT_STEP

/** The time left, or empty while the engine waits for its provider (the status says when it tries again). */
export const queueEta = (entry: QueueEntry): string => (providerWait(entry.live) ? '' : duration(entry.live?.eta_seconds))

/** The client's word for a download, in the stage names of the title page. */
const liveLabel = (entry: QueueRow, live: QueueLive): string => {
  switch (live.status) {
    case 'queued': return `Sent to ${entry.client_name}`
    case 'checking':
      if (providerWait(live)) return ['Verifying', live.step, live.eta_seconds ? `retrying in ${duration(live.eta_seconds)}` : ''].filter(Boolean).join(' · ')
      return ['Verifying', live.step, typeof live.step_percent === 'number' ? `${Math.floor(live.step_percent)}%` : ''].filter(Boolean).join(' · ')
    case 'downloading': return 'Downloading'
    case 'paused': return 'Paused'
    case 'completed': return 'Importing'
    case 'failed': return 'Download failed'
    case 'warning': return 'Stalled'
  }
}

/** What a queue row says about its download, with the same stage names as the title page: moss's import state first,
    then the client's word, else why the client could not say. */
export function queueStatus(entry: QueueEntry): string {
  const row = entry
  if (row.state === 'import_failed') return 'Import failed'
  if (row.state === 'importing') return 'Importing'
  if (row.state === 'imported') return 'Adding to library'
  if (row.live?.seeding) return 'Seeding'
  if (row.state === 'completed') return 'Importing'
  if (row.live) return liveLabel(row, row.live)
  if (row.client_error) return 'Client not reached'
  return 'Not in the client'
}

/** `50% of 2.0 GB`; empty when the client gives no size, and while the release is checked (the status has the
    check's percent). */
export function progress(entry: QueueEntry): string {
  const live = entry.live
  if (!live?.total_bytes || live.status === 'checking') return ''
  const done = live.total_bytes - (live.remaining_bytes ?? 0)
  return `${Math.floor((done / live.total_bytes) * 100)}% of ${bytes(live.total_bytes)}`
}

type QueueColumn = 'title' | 'client' | 'status' | 'progress' | 'episodes' | 'eta' | 'remove'

/** The open downloads, with what each client says now. Remove takes a download out of its client. */
/** Remove a download, with its question: whether to blocklist the release too. `ask(entry)` opens it; render `dialog`.
    The Download page's queue and the phone's Downloads drawer share it. */
export function useQueueRemove() {
  const toast = useToast()
  const remove = useRemoveGrab()
  const [removing, setRemoving] = useState<QueueEntry>()
  const [block, setBlock] = useState(true)
  const [error, setError] = useState<string>()
  const ask = (e: QueueEntry) => { setBlock(true); setError(undefined); setRemoving(e) }
  const confirm = () => {
    if (!removing) return
    remove.mutate(
      { grab: removing.id, blocklist: block },
      {
        onSuccess: () => {
          toast(block ? `Removed and blocked ${removing.release_title}.` : `Removed ${removing.release_title}.`)
          setRemoving(undefined)
        },
        onError: (e) => setError(e instanceof ApiError ? e.message : "Couldn't remove the download."),
      },
    )
  }
  const dialog = removing && (
    <ConfirmDialog
      tone="danger"
      layer="page"
      title={`Remove ${removing.release_title}?`}
      confirmLabel="Remove"
      pendingLabel="Removing…"
      pending={remove.isPending}
      onConfirm={confirm}
      onCancel={() => setRemoving(undefined)}
    >
      <p>kownip removes the download from {removing.client_name}.</p>
      <Switch label="Add the release to the blocklist" checked={block} onChange={setBlock} />
      <p>{block ? 'A request for this title then gets the next release.' : 'A request for this title is cancelled.'}</p>
      {error && <p className="form-error" role="alert">{error}</p>}
    </ConfirmDialog>
  )
  return { ask, dialog }
}

export function QueuePanel() {
  const queueQ = useQueue()
  const prefs = useTablePrefs(QUEUE_TABLE, [])
  const removal = useQueueRemove()
  const retryImport = useRetryGrabImport()
  const requestsQ = useRequests()
  const toast = useToast()
  const showError = useErrorToast()
  const items = queueQ.data?.items ?? []
  /** The episode count of the request a download is for (the request's latest download). */
  const episodes = (e: QueueEntry) => episodesLine(requestsQ.data?.items.find((r) => r.grab_id === e.id))

  const columns: DataTableColumn<QueueEntry, QueueColumn>[] = [
    { id: 'title', header: 'Release', render: (e) => e.release_title, sortValue: (e) => e.release_title, defaultWidth: 420 },
    { id: 'client', header: 'Client', render: (e) => e.client_name, sortValue: (e) => e.client_name },
    {
      id: 'status',
      header: 'Status',
      render: (e) => queueStatus(e),
      cellTitle: (e) => (e.state === 'import_failed' ? e.message : null) ?? e.client_error ?? e.live?.message ?? e.message ?? undefined,
      sortValue: (e) => queueStatus(e),
    },
    {
      id: 'progress',
      header: 'Progress',
      render: (e) => progress(e),
      sortValue: (e) => (e.live?.total_bytes ? 1 - (e.live.remaining_bytes ?? 0) / e.live.total_bytes : -1),
    },
    { id: 'episodes', header: 'Episodes', render: episodes, sortValue: episodes },
    { id: 'eta', header: 'Time left', numeric: true, render: queueEta, sortValue: (e) => e.live?.eta_seconds ?? Number.MAX_SAFE_INTEGER },
    {
      id: 'remove',
      header: 'Remove',
      headerHidden: true,
      render: (e) => (
        <>
          {e.state === 'import_failed' && (
            <button
              type="button"
              className="btn text"
              aria-label={`Retry import of ${e.release_title}`}
              disabled={retryImport.isPending}
              onClick={() => retryImport.mutate(e.id, { onSuccess: () => toast('Trying the import again…'), onError: (err) => showError(err, "Couldn't retry the import") })}
            >
              Retry import
            </button>
          )}
          <button type="button" className="btn text" aria-label={`Remove ${e.release_title}`} onClick={() => removal.ask(e)}>
            Remove
          </button>
        </>
      ),
    },
  ]

  return (
    <>
      {queueQ.isError && !queueQ.data ? (
        <ErrorPanel error={queueQ.error} title="Couldn't load the queue" onRetry={() => void queueQ.refetch()} />
      ) : items.length === 0 && !queueQ.isPending ? (
        <EmptyState className="acq-empty">Nothing is downloading.</EmptyState>
      ) : (
        <DataTable rows={items} columns={columns} rowKey={(e) => e.id} label="Queue" prefs={prefs} pageSize={50} loading={queueQ.isPending} />
      )}
      {removal.dialog}
    </>
  )
}

/** A grab's state in the words of the queue and the history, for a grab the queue does not list now. */
const GRAB_STATE_LABEL: Record<Grab['state'], string> = {
  grabbed: 'Sent to client',
  downloading: 'Downloading',
  completed: 'Importing',
  importing: 'Importing',
  import_failed: 'Import failed',
  imported: 'Imported',
  failed: 'Failed',
  lost: 'Lost',
  removed: 'Removed',
}

/** What a grab row says: the queue's words while the queue lists it, else its state. */
const grabStatus = (g: Grab, live: QueueEntry | undefined): string => (live ? queueStatus(live) : GRAB_STATE_LABEL[g.state] ?? g.state)

type GrabColumn = 'title' | 'client' | 'status' | 'progress' | 'when' | 'remove'

/** Some grabs in any state, with the queue's live words for those it lists: one request's grabs (`request`), or one
    grab (`grab` with no request). `grab` is highlighted. The chip goes back to the whole queue. */
export function GrabsPanel({ request, grab }: { request?: string; grab?: string }) {
  const grabQ = useGrabById(request ? undefined : grab)
  const requestId = request ?? grabQ.data?.request_id ?? undefined
  const grabsQ = useRequestGrabs(requestId)
  const requestsQ = useRequests()
  const queueQ = useQueue()
  const prefs = useTablePrefs(QUEUE_TABLE, [])
  const removal = useQueueRemove()
  const pending = requestId ? grabsQ.isPending : grabQ.isPending
  const error = requestId ? grabsQ.error : grabQ.error
  const items: Grab[] = requestId ? grabsQ.data?.items ?? [] : grabQ.data ? [grabQ.data] : []
  const live = (g: Grab) => queueQ.data?.items.find((e) => e.id === g.id)
  const req = requestId ? requestsQ.data?.items.find((r) => r.id === requestId) : undefined
  const heading = requestId
    ? `Downloads for ${req ? requestTitle(req) : 'one request'}`
    : `Download: ${grabQ.data?.release_title ?? 'one grab'}`

  const columns: DataTableColumn<Grab, GrabColumn>[] = [
    { id: 'title', header: 'Release', render: (g) => g.release_title, sortValue: (g) => g.release_title, defaultWidth: 420 },
    { id: 'client', header: 'Client', render: (g) => g.client_name, sortValue: (g) => g.client_name },
    {
      id: 'status',
      header: 'Status',
      render: (g) => grabStatus(g, live(g)),
      cellTitle: (g) => g.message ?? live(g)?.client_error ?? live(g)?.live?.message ?? undefined,
      sortValue: (g) => grabStatus(g, live(g)),
    },
    { id: 'progress', header: 'Progress', render: (g) => { const e = live(g); return e ? progress(e) : '' } },
    { id: 'when', header: 'Grabbed', render: (g) => when(g.created_at), sortValue: (g) => g.created_at },
    {
      id: 'remove',
      header: 'Remove',
      headerHidden: true,
      render: (g) => {
        const e = live(g)
        return e ? <button type="button" className="btn text" aria-label={`Remove ${g.release_title}`} onClick={() => removal.ask(e)}>Remove</button> : null
      },
    },
  ]

  return (
    <>
      <p className="acq-focus">
        <span className="acq-focus-chip">
          <span className="acq-focus-text">{heading}</span>
          <Link className="acq-focus-clear" to={DOWNLOAD_PATH} aria-label="Show the whole queue">×</Link>
        </span>
      </p>
      {error && items.length === 0 ? (
        <ErrorPanel
          error={error}
          title="Couldn't load the downloads"
          onRetry={() => void (requestId ? grabsQ.refetch() : grabQ.refetch())}
        />
      ) : items.length === 0 && !pending ? (
        <EmptyState className="acq-empty">{requestId ? 'This request has no download yet.' : 'There is no download with this id.'}</EmptyState>
      ) : (
        <DataTable
          rows={items}
          columns={columns}
          rowKey={(g) => g.id}
          label={heading}
          prefs={prefs}
          pageSize={50}
          loading={pending}
          selectedIds={grab ? new Set([grab]) : undefined}
          initialSort={{ id: 'when', dir: 'desc' }}
        />
      )}
      {removal.dialog}
    </>
  )
}

const RESULT_LABEL: Record<string, string> = {
  imported: 'Imported',
  import_failed: 'Import failed',
  failed: 'Failed',
  lost: 'Lost',
  removed: 'Removed',
}

type HistoryColumn = 'title' | 'quality' | 'client' | 'result' | 'message' | 'when'

/** The finished downloads, newest first. A button loads the older ones. */
export function HistoryPanel() {
  const historyQ = useHistory()
  const prefs = useTablePrefs(HISTORY_TABLE, [])
  const items: Grab[] = historyQ.data?.pages.flatMap((p) => p.items) ?? []
  const columns: DataTableColumn<Grab, HistoryColumn>[] = [
    { id: 'title', header: 'Release', render: (g) => g.release_title, sortValue: (g) => g.release_title, defaultWidth: 420 },
    { id: 'quality', header: 'Quality', render: (g) => g.quality ?? '', sortValue: (g) => g.quality ?? '' },
    { id: 'client', header: 'Client', render: (g) => g.client_name, sortValue: (g) => g.client_name },
    { id: 'result', header: 'Result', render: (g) => RESULT_LABEL[g.state] ?? g.state, sortValue: (g) => g.state },
    { id: 'message', header: 'Reason', render: (g) => g.message ?? '', defaultWidth: 280 },
    { id: 'when', header: 'Grabbed', render: (g) => when(g.created_at), sortValue: (g) => g.created_at },
  ]
  return (
    <>
      {historyQ.isError && !historyQ.data ? (
        <ErrorPanel error={historyQ.error} title="Couldn't load the history" onRetry={() => void historyQ.refetch()} />
      ) : items.length === 0 && !historyQ.isPending ? (
        <EmptyState className="acq-empty">No download has finished yet.</EmptyState>
      ) : (
        <DataTable rows={items} columns={columns} rowKey={(g) => g.id} label="History" prefs={prefs} pageSize={50} loading={historyQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
      )}
      {historyQ.hasNextPage && (
        <button type="button" className="btn acq-more" disabled={historyQ.isFetchingNextPage} onClick={() => void historyQ.fetchNextPage()}>
          {historyQ.isFetchingNextPage ? 'Loading…' : 'Show older downloads'}
        </button>
      )}
    </>
  )
}

type BlockColumn = 'title' | 'reason' | 'when' | 'remove'

/** The releases kownip does not grab again. */
export function BlocklistPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const blockedQ = useBlocklist()
  const unblock = useDeleteBlocked()
  const blockPrefs = useTablePrefs(BLOCKED_TABLE, [])
  const blocked = blockedQ.data?.items ?? []
  const blockColumns: DataTableColumn<(typeof blocked)[number], BlockColumn>[] = [
    { id: 'title', header: 'Release', render: (b) => b.release_title, sortValue: (b) => b.release_title, defaultWidth: 420 },
    { id: 'reason', header: 'Reason', render: (b) => b.reason, sortValue: (b) => b.reason },
    { id: 'when', header: 'Added', render: (b) => when(b.created_at), sortValue: (b) => b.created_at },
    {
      id: 'remove',
      header: 'Remove',
      headerHidden: true,
      render: (b) => (
        <button
          type="button"
          className="btn text"
          aria-label={`Remove ${b.release_title} from the blocklist`}
          onClick={() => unblock.mutate(b.id, { onSuccess: () => toast('The release can be grabbed again.'), onError: (e) => showError(e, "Couldn't remove the entry") })}
        >
          Remove
        </button>
      ),
    },
  ]
  if (blockedQ.isError && !blockedQ.data) {
    return <ErrorPanel error={blockedQ.error} title="Couldn't load the blocklist" onRetry={() => void blockedQ.refetch()} />
  }
  if (blocked.length === 0 && !blockedQ.isPending) return <EmptyState className="acq-empty">No release is blocked.</EmptyState>
  return <DataTable rows={blocked} columns={blockColumns} rowKey={(b) => b.id} label="Blocklist" prefs={blockPrefs} pageSize={25} loading={blockedQ.isPending} />
}

// --- requests ----------------------------------------------------------------------

type RequestColumn = 'what' | 'by' | 'library' | 'state' | 'episodes' | 'reason' | 'when' | 'actions'

/** A request's state, in the stage names of the title page. `wanted` is "Not found yet" unless a search runs now
    (see `requestLabel`). */
export const STATE_LABEL: Record<TitleRequest['state'], string> = {
  pending: 'Waiting for approval',
  wanted: 'Not found yet',
  grabbed: 'Downloading',
  available: 'Added',
  declined: 'Declined',
  cancelled: 'Cancelled',
}

/** A request's stage: "Searching" while a search runs now, else its state's name. */
export const requestLabel = (r: TitleRequest): string => (r.searching && r.state === 'wanted' ? 'Searching' : STATE_LABEL[r.state])

/** `The Movie (2021) · season 2 · episodes 1, 2`; the id when the title is gone. A series request with no season (moss
    splits it per season later) reads `· all seasons`. */
export function requestTitle(r: TitleRequest): string {
  const name = r.title ? `${r.title}${r.year ? ` (${r.year})` : ''}` : r.metadata_id
  const season = r.season != null ? ` · season ${r.season}` : r.kind === 'episode' ? ' · all seasons' : ''
  return `${name}${season}${r.episodes.length ? ` · episodes ${r.episodes.join(', ')}` : ''}`
}

/** The requests. `waiting` lists those that wait for approval, with Approve and Decline; `all` lists every request,
    with its state, Search now and Cancel. */
export function RequestsPanel({ view }: { view: 'waiting' | 'all' }) {
  const toast = useToast()
  const showError = useErrorToast()
  const requestsQ = useRequests()
  const librariesQ = useLibraries()
  const act = useActOnRequest()
  const cancel = useCancelRequest()
  const prefs = useTablePrefs(view === 'waiting' ? WAITING_TABLE : REQUESTS_TABLE, [])
  const [cancelling, setCancelling] = useState<TitleRequest>()
  const all = requestsQ.data?.items ?? []
  const items = view === 'waiting' ? all.filter((r) => r.state === 'pending') : all
  const libraryName = (id: string) => librariesQ.data?.items.find((l) => l.id === id)?.name ?? ''

  const run = (r: TitleRequest, action: RequestAction) =>
    act.mutate(
      { requestId: r.id, action },
      {
        onSuccess: () => toast({ approve: 'Approved the request.', decline: 'Declined the request.', search: 'Search started.' }[action]),
        onError: (e) => showError(e, "Couldn't change the request"),
      },
    )

  const columns: DataTableColumn<TitleRequest, RequestColumn>[] = [
    { id: 'what', header: 'Title', render: requestTitle, sortValue: requestTitle, defaultWidth: 320 },
    { id: 'by', header: 'Requested by', render: (r) => r.requested_by ?? '', sortValue: (r) => r.requested_by ?? '' },
    { id: 'library', header: 'Library', render: (r) => libraryName(r.library_id), sortValue: (r) => libraryName(r.library_id) },
    ...(view === 'all'
      ? [
          { id: 'state', header: 'State', render: requestLabel, sortValue: requestLabel },
          { id: 'episodes', header: 'Episodes', render: (r: TitleRequest) => episodesLine(r), sortValue: (r: TitleRequest) => r.episodes_total ?? -1 },
          { id: 'reason', header: 'Last result', render: (r: TitleRequest) => r.reason ?? '', defaultWidth: 280 },
        ] satisfies DataTableColumn<TitleRequest, RequestColumn>[]
      : []),
    { id: 'when', header: 'Asked', render: (r) => when(r.created_at), sortValue: (r) => r.created_at },
    {
      id: 'actions',
      header: 'Actions',
      headerHidden: true,
      render: (r) => (
        <span className="acq-row-actions">
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => run(r, 'approve')}>Approve</button>}
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => run(r, 'decline')}>Decline</button>}
          {view === 'all' && r.state === 'wanted' && <button type="button" className="btn text" onClick={() => run(r, 'search')}>Search now</button>}
          {view === 'all' && (r.state === 'pending' || r.state === 'wanted' || r.state === 'grabbed') && (
            <button type="button" className="btn text" onClick={() => setCancelling(r)}>Cancel</button>
          )}
          {r.job_id && <Link className="btn text" to={`/jobs/${encodeURIComponent(r.job_id)}`} aria-label={`View job for ${requestTitle(r)}`}>View job</Link>}
          {r.grab_id && <Link className="btn text" to={requestDownloadsPath(r.id)} aria-label={`View downloads for ${requestTitle(r)}`}>View downloads</Link>}
        </span>
      ),
    },
  ]

  if (requestsQ.isError && !requestsQ.data) return <ErrorPanel error={requestsQ.error} title="Couldn't load the requests" onRetry={() => void requestsQ.refetch()} />
  return (
    <div className="acq-requests">
      {items.length === 0 && !requestsQ.isPending ? (
        <EmptyState className="acq-empty">{view === 'waiting' ? 'No request waits for approval.' : 'Nobody asked for a title yet.'}</EmptyState>
      ) : (
        <DataTable
          rows={items}
          columns={columns}
          rowKey={(r) => r.id}
          label={view === 'waiting' ? 'Waiting requests' : 'Requests'}
          prefs={prefs}
          pageSize={25}
          loading={requestsQ.isPending}
          initialSort={{ id: 'when', dir: view === 'waiting' ? 'asc' : 'desc' }}
        />
      )}
      {cancelling && (
        <ConfirmDialog
          tone="danger"
          layer="page"
          title="Cancel the request?"
          confirmLabel="Cancel request"
          pendingLabel="Cancelling…"
          pending={cancel.isPending}
          onConfirm={() => cancel.mutate(cancelling.id, {
            onSuccess: () => { setCancelling(undefined); toast('Cancelled the request.') },
            onError: (e) => { setCancelling(undefined); showError(e, "Couldn't cancel the request") },
          })}
          onCancel={() => setCancelling(undefined)}
        >
          <p>kownip stops looking for it. A download in progress stays in its client.</p>
        </ConfirmDialog>
      )}
    </div>
  )
}

/** The server setting that makes a user's request wait for an administrator. */
const APPROVAL_KEY = 'KOWNIP_ACQUISITION_REQUIRE_APPROVAL'

/** The request settings: approval, and the quality profile each library's requests use when they name none. */
export function RequestSettingsPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const librariesQ = useLibraries()
  const profilesQ = useQualityProfiles()
  const defaultsQ = useLibraryProfiles()
  const setDefault = useSetLibraryProfile()
  const approval = settingsQ.data?.items.find((s) => settingsKey(s.key) === APPROVAL_KEY)
  const libraries = byName(librariesQ.data?.items ?? [])
  const profiles = byName(profilesQ.data?.items ?? [])
  const defaultOf = (library: string) => defaultsQ.data?.items.find((d) => d.library_id === library)?.profile_id ?? ''

  const failed = (settingsQ.isError && !settingsQ.data) || (librariesQ.isError && !librariesQ.data)
  if (failed) {
    return <ErrorPanel error={settingsQ.error ?? librariesQ.error} title="Couldn't load the request settings" onRetry={() => { void settingsQ.refetch(); void librariesQ.refetch() }} />
  }
  return (
    <div className="acq-request-settings">
      <Surface variant="panel" className="acq-settings-panel">
        <h2>Approval</h2>
        {approval ? (
          <>
            <Switch
              label="Requests need approval"
              checked={String(approval.value ?? approval.default ?? 'true') === 'true'}
              disabled={patch.isPending || approval.writable === false}
              onChange={(on) => patch.mutate({ [approval.key]: on ? 'true' : 'false' }, {
                onSuccess: () => toast(on ? 'Requests now wait for approval.' : 'Requests are now searched at once.'),
                onError: (e) => showError(e, "Couldn't change the setting"),
              })}
            />
            <p className="acq-help">When this is off, a request is searched as soon as it is made. An administrator's request never waits.</p>
          </>
        ) : (
          <p className="acq-help">{settingsQ.isPending ? 'Loading…' : 'This version of kownip has no approval setting.'}</p>
        )}
      </Surface>
      <Surface variant="panel" className="acq-settings-panel">
        <h2>Default profile</h2>
        <p className="acq-help">The quality profile a request for each library uses. With none set, kownip uses the first profile by name.</p>
        {libraries.length === 0 && !librariesQ.isPending ? (
          <EmptyState className="acq-empty">Add a library first.</EmptyState>
        ) : (
          <ul className="acq-default-list" aria-label="Default profiles">
            {libraries.map((library) => (
              <li key={library.id}>
                <label htmlFor={`default-${library.id}`}>{library.name}</label>
                <select
                  id={`default-${library.id}`}
                  value={defaultOf(library.id)}
                  disabled={setDefault.isPending}
                  onChange={(e) => setDefault.mutate(
                    { library: library.id, profile: e.target.value || null },
                    { onSuccess: () => toast(`Saved the default profile of ${library.name}.`), onError: (err) => showError(err, "Couldn't save the default profile") },
                  )}
                >
                  <option value="">The first profile by name</option>
                  {profiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                </select>
              </li>
            ))}
          </ul>
        )}
      </Surface>
    </div>
  )
}
