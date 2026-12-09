/* The panels of the Requests, Releases and Download pages: indexers, download clients (with remote path mappings
   and each client's queue), release search, the download queue, history and blocklist, the requests and the
   request settings. The rules that judge a release (profiles, formats, sizes) are in ReleaseSettings. */
import { useState, type FormEvent, type ReactNode } from 'react'
import { AddIcon, ApiError, ConfirmDialog, DownloadIcon, Drawer, ErrorPanel, InfoIcon, PauseIcon, PlayIcon, SearchIcon, Segmented, Select, SkeletonBar, Surface, Switch, TextInput, TrashIcon, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { AppLink, Link } from '../router'
import { canResume, indexerPause, useGrab, useIndexers, useResumeIndexer, useSearchReleases, type FoundRelease, type Indexer, type ReleaseSearchInput } from '../api/queries/indexers'
import { useLibraryProfiles, useSetLibraryProfile, useQualityProfiles } from '../api/queries/qualities'
import { useActOnRequest, useCancelRequest, useRequest, useRequests, type RequestAction, type RequestState, type TitleRequest } from '../api/queries/requests'
import { clientEngineName, kindInfo, useClientItems, useClients, useFastStart, useDeleteMapping, useMappings, useSaveMapping, type DownloadClient } from '../api/queries/downloadClients'
import { useHistory, usePauseGrab, useDownloadQueue, useRemoveGrab, useResumeGrab, useRetryGrabImport, useBlocklist, useDeleteBlocked, useGrabById, useRequestGrabs, type Grab, type QueueEntry } from '../api/queries/downloads'
import { usePatchSettings, useSettings } from '../api/queries/settings'
import { useLibraries } from '../api/queries/libraries'
import { ClientModal } from '../components/ClientModal'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { IndexerModal } from '../components/IndexerModal'
import { AddCard, SettingsCard } from '../components/SettingsCard'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { ADMIN_TABLES } from '../storageKeys'
import { episodesLine, PROVIDER_WAIT_STEP } from '../../title/acquisition'
import { useQualityName } from '../../title/qualityNames'
import { DOWNLOAD_PATH, requestDownloadsPath } from '../components/navItems'
import { byName, gigabytes } from './acquisitionModel'
import { settingsKey } from './settingsModel'
import './AcquisitionDownloads.css'

const SEARCH_TABLE = localStorageTablePrefs(ADMIN_TABLES.acquisitionSearch)
const QUEUE_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloadQueue)
const HISTORY_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloadHistory)
const BLOCKED_TABLE = localStorageTablePrefs(ADMIN_TABLES.acquisitionBlocklist)
const WAITING_TABLE = localStorageTablePrefs(ADMIN_TABLES.requestsWaiting)
const REQUESTS_TABLE = localStorageTablePrefs(ADMIN_TABLES.requestsAll)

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
  const qualityName = useQualityName()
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
    { id: 'quality', header: 'Quality', render: (r) => qualityName(r.quality), sortValue: (r) => r.quality },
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

// --- download rows: the cells the queue, the history and one request's downloads share -------------------

/** The colour of a status: green while it moves, amber when it waits on something, red when it needs you. */
export type StatusTone = 'positive' | 'warning' | 'negative' | 'muted'

/** `The Movie (2021)` for a film, the show's name for an episode; the release name when the grab has no target. */
export function targetTitle(g: Pick<Grab, 'target' | 'release_title'>): string {
  const t = g.target
  if (!t) return g.release_title
  return t.kind === 'movie' && t.year ? `${t.title} (${t.year})` : t.title
}

const two = (n: number) => String(n).padStart(2, '0')

/** The Episode cell. `main` is `3x12`, `2x01–10`, `Season 2` or `Film`; `absolute` is the anime number of one episode;
    `sub` is the episode's title or `10 episodes`. Null when the grab has no target. */
export interface EpisodeLabel { main: string; absolute?: number; sub?: string }

export function episodeLabel(target: Grab['target']): EpisodeLabel | null {
  if (!target) return null
  if (target.kind === 'movie') return { main: 'Film' }
  const episodes = [...(target.episodes ?? [])].sort((a, b) => a.number - b.number)
  const season = target.season
  if (episodes.length === 0) return season != null ? { main: `Season ${season}` } : null
  const prefix = season != null ? `${season}x` : 'E'
  const first = episodes[0]!
  if (episodes.length === 1) {
    return { main: `${prefix}${two(first.number)}`, ...(first.absolute != null ? { absolute: first.absolute } : {}), ...(first.title ? { sub: first.title } : {}) }
  }
  const last = episodes[episodes.length - 1]!
  return { main: `${prefix}${two(first.number)}–${two(last.number)}`, sub: `${episodes.length} episodes` }
}

/** Sorts films first, then by season and first episode. */
const episodeSort = (target: Grab['target']): number => {
  if (!target || target.kind === 'movie') return -1
  const numbers = (target.episodes ?? []).map((e) => e.number)
  return (target.season ?? 0) * 10_000 + (numbers.length ? Math.min(...numbers) : 0)
}

/** The status word of a queue row: `queueStatus` with the check's step and the client's name moved to the line under it. */
export function statusWord(entry: QueueEntry): string {
  const status = queueStatus(entry)
  const live = entry.live
  if (live && status === liveLabel(entry, live)) {
    if (live.status === 'checking') return 'Verifying'
    if (live.status === 'queued') return 'Sent to client'
  }
  return status
}

/** The tone of a queue row, in the order `queueStatus` reads it. */
export function statusTone(entry: QueueEntry): StatusTone {
  if (entry.state === 'import_failed') return 'negative'
  if (entry.state === 'importing' || entry.state === 'imported') return 'positive'
  if (entry.live?.seeding) return 'muted'
  if (entry.state === 'completed') return 'positive'
  const live = entry.live
  if (!live) return entry.client_error ? 'negative' : 'muted'
  switch (live.status) {
    case 'downloading':
    case 'completed': return 'positive'
    case 'paused':
    case 'warning': return 'warning'
    case 'checking': return providerWait(live) ? 'warning' : 'muted'
    case 'failed': return 'negative'
    case 'queued': return 'muted'
  }
}

/** The percent of a queue row: the download's while the client knows the size, the check's step while it checks.
    Null when neither is known, or when the row shows an error. */
export function progressPercent(entry: QueueEntry): number | null {
  if (entry.state === 'import_failed') return null
  const live = entry.live
  if (!live) return null
  if (live.status === 'checking') return !providerWait(live) && typeof live.step_percent === 'number' ? Math.floor(live.step_percent) : null
  if (!live.total_bytes) return null
  return Math.floor(((live.total_bytes - (live.remaining_bytes ?? 0)) / live.total_bytes) * 100)
}

/** `1.4 of 2.2 GB`: the part done, in the unit of the whole. */
export function bytesOf(done: number, total: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let unit = 0
  while (total / 1000 ** unit >= 1000 && unit < units.length - 1) unit++
  const whole = unit === 0 || total / 1000 ** unit >= 100
  const show = (n: number) => { const v = n / 1000 ** unit; return whole ? String(Math.round(v)) : v.toFixed(1) }
  return `${show(done)} of ${show(total)} ${units[unit]}`
}

/** The third line of a queue row's status: the sizes and the time left, the check's step, the client's name while the
    download waits in it, or the error (`error`) that replaces the bar. */
export function statusDetail(entry: QueueEntry): { text: string; error: boolean } {
  if (entry.state === 'import_failed') return { text: entry.message ?? '', error: true }
  const live = entry.live
  if (!live) return entry.client_error ? { text: entry.client_error, error: true } : { text: '', error: false }
  if (live.status === 'failed') return { text: live.message ?? '', error: true }
  if (live.status === 'checking') {
    const retry = providerWait(live) && live.eta_seconds ? `retrying in ${duration(live.eta_seconds)}` : ''
    return { text: [live.step, retry].filter(Boolean).join(' · '), error: false }
  }
  if (live.status === 'queued') return { text: [entry.client_name, bytes(live.total_bytes)].filter(Boolean).join(' · '), error: false }
  const size = live.total_bytes ? bytesOf(live.total_bytes - (live.remaining_bytes ?? 0), live.total_bytes) : ''
  const eta = queueEta(entry)
  const why = live.status === 'warning' ? live.message ?? '' : ''
  return { text: [size, why || (eta ? `${eta} left` : '')].filter(Boolean).join(' · '), error: false }
}

/** The counts of the queue's summary line. `needsYou`: failed imports, unreachable clients, failed or stalled downloads. */
export function queueSummary(items: QueueEntry[]): { total: number; downloading: number; needsYou: number; bytesLeft: number } {
  let downloading = 0
  let needsYou = 0
  let bytesLeft = 0
  for (const e of items) {
    if (statusWord(e) === 'Downloading') downloading++
    if (e.state === 'import_failed' || (!e.live && e.client_error) || e.live?.status === 'failed' || e.live?.status === 'warning') needsYou++
    bytesLeft += e.live?.remaining_bytes ?? 0
  }
  return { total: items.length, downloading, needsYou, bytesLeft }
}

/** The counts of the history's summary line, over the loaded rows. `failed` counts failed downloads and imports. */
export function historySummary(items: Grab[]): { total: number; imported: number; failed: number; removed: number; lost: number } {
  const count = (...states: Grab['state'][]) => items.filter((g) => states.includes(g.state)).length
  return { total: items.length, imported: count('imported'), failed: count('failed', 'import_failed'), removed: count('removed'), lost: count('lost') }
}

/** `Today, 14:02`, `Yesterday, 09:10`, `1 Dec, 22:15`, `1 Dec 2025`: when a grab was made, short. */
export function shortDate(iso: string, now = new Date()): string {
  const d = new Date(iso)
  const time = d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  const dayStart = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime()
  const days = Math.round((dayStart(now) - dayStart(d)) / 86_400_000)
  if (days === 0) return `Today, ${time}`
  if (days === 1) return `Yesterday, ${time}`
  if (d.getFullYear() === now.getFullYear()) return `${d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' })}, ${time}`
  return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' })
}

/** The title page of the library row the grab was started from, with the hero open. Null when the target names no
    row (an old grab, or one made before the title was in the library). */
export function titleHref(target: Grab['target']): string | null {
  return target?.title_id ? `/title/${encodeURIComponent(target.title_id)}` : null
}

/** The title page of the series, focused on the grab's first episode (a season pack's lowest one). Null for a film, a
    whole season or a target without the row ids. */
export function episodeHref(target: Grab['target']): string | null {
  const base = titleHref(target)
  if (!base || target?.kind !== 'episode') return null
  const first = [...(target.episodes ?? [])].sort((a, b) => a.number - b.number)[0]
  return first?.id ? `${base}?episode=${encodeURIComponent(first.id)}` : null
}

/** The Title cell: the title (with the film's year), linked to its title page, then the release name, faint, on one
    line. */
function TitleCell({ g }: { g: Pick<Grab, 'target' | 'release_title'> }) {
  const href = titleHref(g.target)
  return (
    <>
      {href ? <AppLink className="dl-t1 dl-link" to={href}>{targetTitle(g)}</AppLink> : <span className="dl-t1">{targetTitle(g)}</span>}
      {g.target && <span className="dl-t2">{g.release_title}</span>}
    </>
  )
}

/** The Episode cell: `3x12 (60)` over the episode's title, `2x01–10` over the count, or `Film`. */
function EpisodeCell({ target }: { target: Grab['target'] }) {
  const label = episodeLabel(target)
  if (!label) return null
  const href = episodeHref(target)
  const main = (
    <>
      {label.main}
      {label.absolute != null && <span className="dl-abs"> ({label.absolute})</span>}
    </>
  )
  return (
    <>
      {href ? (
        // The series page opens with the hero folded, so the focused episode is in view.
        <AppLink className="dl-t1 dl-ep dl-link" to={href} state={{ collapseHero: true }}>{main}</AppLink>
      ) : (
        <span className="dl-t1 dl-ep">{main}</span>
      )}
      {label.sub && <span className="dl-t2 dl-ep-sub">{label.sub}</span>}
    </>
  )
}

function QualityCell({ quality }: { quality: string | null }) {
  const qualityName = useQualityName()
  return quality ? <span className="pill neutral"><span className="pill-label">{qualityName(quality)}</span></span> : null
}

/** `+1200`, `-50`, `0`. */
const signed = (n: number) => (n > 0 ? `+${n}` : String(n))

/** The Formats cell: each custom format the release matched with its score, then its languages. */
function FormatsCell({ g }: { g: Pick<Grab, 'custom_formats' | 'languages'> }) {
  if (g.custom_formats.length === 0 && g.languages.length === 0) return null
  return (
    <span className="dl-chips">
      {g.custom_formats.map((f) => (
        <span key={f.name} className="dl-cf">{f.name} <span className="dl-cf-score">{signed(f.score)}</span></span>
      ))}
      {g.languages.map((l) => <span key={l} className="dl-lang">{l}</span>)}
    </span>
  )
}

/** The hover text of the Formats cell. */
const formatsTitle = (g: Pick<Grab, 'custom_formats' | 'languages'>) =>
  [...g.custom_formats.map((f) => `${f.name} ${signed(f.score)}`), ...g.languages].join(', ') || undefined

/** The total custom format score, for sorting. */
const formatScore = (g: Pick<Grab, 'custom_formats'>) => g.custom_formats.reduce((sum, f) => sum + f.score, 0)

/** The Status cell: the word in its tone with the percent, the bar while the percent is known, and the detail line. */
function StatusCell({ word, tone, percent, detail }: { word: string; tone: StatusTone; percent: number | null; detail: { text: string; error: boolean } }) {
  const bar = percent != null && !detail.error
  return (
    <>
      <span className="dl-st">
        <span className={`dl-word tone-${tone}`}>{word}</span>
        {bar && <span className="dl-pct">{percent}%</span>}
      </span>
      {bar && (
        <span className={`dl-bar tone-${tone}`} aria-hidden="true">
          <span style={{ width: `${Math.min(100, Math.max(0, percent))}%` }} />
        </span>
      )}
      {detail.text && <span className={detail.error ? 'dl-t3 dl-error' : 'dl-t3'}>{detail.text}</span>}
    </>
  )
}

const QueueStatusCell = ({ entry }: { entry: QueueEntry }) => (
  <StatusCell word={statusWord(entry)} tone={statusTone(entry)} percent={progressPercent(entry)} detail={statusDetail(entry)} />
)

/** The row's actions: Retry import on a failed import (always shown), then Pause or Resume where the client can pause,
    then Remove. The icon buttons show on hover at desktop width. */
function QueueActions({ entry, onRemove }: { entry: QueueEntry; onRemove: (e: QueueEntry) => void }) {
  const toast = useToast()
  const showError = useErrorToast()
  const retryImport = useRetryGrabImport()
  const pause = usePauseGrab()
  const resume = useResumeGrab()
  const paused = entry.live?.status === 'paused'
  return (
    <span className="dl-acts">
      {entry.state === 'import_failed' && (
        <button
          type="button"
          className="btn text dl-retry"
          aria-label={`Retry import of ${entry.release_title}`}
          disabled={retryImport.isPending}
          onClick={() => retryImport.mutate(entry.id, { onSuccess: () => toast('Trying the import again…'), onError: (err) => showError(err, "Couldn't retry the import") })}
        >
          Retry import
        </button>
      )}
      {entry.can_pause && (paused ? (
        <button
          type="button"
          className="icon-btn dl-ib"
          aria-label={`Resume ${entry.release_title}`}
          title="Resume"
          disabled={resume.isPending}
          onClick={() => resume.mutate(entry.id, { onSuccess: () => toast(`Resumed ${entry.release_title}.`), onError: (err) => showError(err, "Couldn't resume the download") })}
        >
          <PlayIcon />
        </button>
      ) : (
        <button
          type="button"
          className="icon-btn dl-ib"
          aria-label={`Pause ${entry.release_title}`}
          title="Pause"
          disabled={pause.isPending}
          onClick={() => pause.mutate(entry.id, { onSuccess: () => toast(`Paused ${entry.release_title}.`), onError: (err) => showError(err, "Couldn't pause the download") })}
        >
          <PauseIcon />
        </button>
      ))}
      <button type="button" className="icon-btn dl-ib" aria-label={`Remove ${entry.release_title}`} title="Remove" onClick={() => onRemove(entry)}>
        <TrashIcon />
      </button>
    </span>
  )
}

/** One part of a summary line: the number in the text colour, then its words. */
const Part = ({ n, children, tone }: { n: string | number; children: string; tone?: 'negative' }) => (
  <span className="dl-part"><b className={tone ? `tone-${tone}` : undefined}>{n}</b>{children}</span>
)

/** The line over a table. The caller leaves out the parts at zero. */
const Summary = ({ children }: { children: ReactNode }) => <p className="dl-summary">{children}</p>

// The columns the queue and one request's downloads share. Title takes the slack.
const TITLE_COLUMN = { id: 'title', header: 'Title', hideable: false, minWidth: 240, cellClassName: 'dl-title', label: false } as const
const EPISODE_COLUMN = { id: 'episode', header: 'Episode', defaultWidth: 136, cellClassName: 'dl-episode', label: false } as const
const QUALITY_COLUMN = { id: 'quality', header: 'Quality', defaultWidth: 156, cellClassName: 'dl-quality', label: false } as const
const FORMATS_COLUMN = { id: 'formats', header: 'Formats', defaultWidth: 196, cellClassName: 'dl-formats', label: false } as const
const ACT_COLUMN = { id: 'act', header: 'Actions', headerHidden: true, hideable: false, resizable: false, label: false, cellClassName: 'act dl-act', pinned: 'right' } as const

type QueueColumn = 'title' | 'episode' | 'quality' | 'formats' | 'status' | 'act'

/** The open downloads, with what each client says now, and a summary line over them. */
export function QueuePanel() {
  const queueQ = useDownloadQueue()
  const prefs = useTablePrefs(QUEUE_TABLE, [])
  const removal = useQueueRemove()
  const items = queueQ.data?.items ?? []
  const sum = queueSummary(items)

  const columns: DataTableColumn<QueueEntry, QueueColumn>[] = [
    { ...TITLE_COLUMN, render: (e) => <TitleCell g={e} />, cellTitle: (e) => e.release_title, sortValue: (e) => targetTitle(e).toLowerCase() },
    { ...EPISODE_COLUMN, render: (e) => <EpisodeCell target={e.target} />, cellTitle: (e) => episodeLabel(e.target)?.sub, sortValue: (e) => episodeSort(e.target) },
    { ...QUALITY_COLUMN, render: (e) => <QualityCell quality={e.quality} />, cellTitle: (e) => e.quality ?? undefined, sortValue: (e) => e.quality ?? '' },
    { ...FORMATS_COLUMN, render: (e) => <FormatsCell g={e} />, cellTitle: (e) => formatsTitle(e), sortValue: (e) => formatScore(e) },
    {
      id: 'status',
      header: 'Status',
      defaultWidth: 216,
      cellClassName: 'dl-status',
      label: false,
      render: (e) => <QueueStatusCell entry={e} />,
      cellTitle: (e) => (e.state === 'import_failed' ? e.message : null) ?? e.client_error ?? e.live?.message ?? e.message ?? undefined,
      sortValue: (e) => statusWord(e),
    },
    { ...ACT_COLUMN, defaultWidth: 164, render: (e) => <QueueActions entry={e} onRemove={removal.ask} /> },
  ]

  return (
    <>
      {queueQ.isError && !queueQ.data ? (
        <ErrorPanel error={queueQ.error} title="Couldn't load the queue" onRetry={() => void queueQ.refetch()} />
      ) : items.length === 0 && !queueQ.isPending ? (
        <EmptyState className="acq-empty">Nothing is downloading.</EmptyState>
      ) : (
        <>
          {items.length > 0 && (
            <Summary>
              <Part n={sum.total}> in the queue</Part>
              {sum.downloading > 0 && <Part n={sum.downloading}> downloading</Part>}
              {sum.needsYou > 0 && <Part n={sum.needsYou} tone="negative"> needs you</Part>}
              {sum.bytesLeft > 0 && <Part n={bytes(sum.bytesLeft)}> left</Part>}
            </Summary>
          )}
          <DataTable className="dl-table dt-flat" rows={items} columns={columns} rowKey={(e) => e.id} label="Queue" prefs={prefs} pageSize={50} loading={queueQ.isPending} />
        </>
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

/** The tone of a grab's state, for a grab the queue does not list now. */
const GRAB_STATE_TONE: Record<Grab['state'], StatusTone> = {
  grabbed: 'muted',
  downloading: 'positive',
  completed: 'positive',
  importing: 'positive',
  import_failed: 'negative',
  imported: 'positive',
  failed: 'negative',
  lost: 'warning',
  removed: 'muted',
}

/** What a grab row says: the queue's words while the queue lists it, else its state. */
const grabStatus = (g: Grab, live: QueueEntry | undefined): string => (live ? statusWord(live) : GRAB_STATE_LABEL[g.state] ?? g.state)

type GrabColumn = 'title' | 'episode' | 'quality' | 'formats' | 'status' | 'when' | 'act'

/** Some grabs in any state, with the queue's live words for those it lists: one request's grabs (`request`), or one
    grab (`grab` with no request). `grab` is highlighted. The chip goes back to the whole queue. */
export function GrabsPanel({ request, grab }: { request?: string; grab?: string }) {
  const grabQ = useGrabById(request ? undefined : grab)
  const requestId = request ?? grabQ.data?.request_id ?? undefined
  const grabsQ = useRequestGrabs(requestId)
  const requestQ = useRequest(requestId)
  const queueQ = useDownloadQueue()
  const prefs = useTablePrefs(QUEUE_TABLE, [])
  const removal = useQueueRemove()
  const pending = requestId ? grabsQ.isPending : grabQ.isPending
  const error = requestId ? grabsQ.error : grabQ.error
  const items: Grab[] = requestId ? grabsQ.data?.items ?? [] : grabQ.data ? [grabQ.data] : []
  const live = (g: Grab) => queueQ.data?.items.find((e) => e.id === g.id)
  const req = requestQ.data
  const heading = requestId
    ? `Downloads for ${req ? requestTitle(req) : 'one request'}`
    : `Download: ${grabQ.data?.release_title ?? 'one grab'}`

  const columns: DataTableColumn<Grab, GrabColumn>[] = [
    { ...TITLE_COLUMN, render: (g) => <TitleCell g={g} />, cellTitle: (g) => g.release_title, sortValue: (g) => targetTitle(g).toLowerCase() },
    { ...EPISODE_COLUMN, render: (g) => <EpisodeCell target={g.target} />, cellTitle: (g) => episodeLabel(g.target)?.sub, sortValue: (g) => episodeSort(g.target) },
    { ...QUALITY_COLUMN, render: (g) => <QualityCell quality={g.quality} />, cellTitle: (g) => g.quality ?? undefined, sortValue: (g) => g.quality ?? '' },
    { ...FORMATS_COLUMN, render: (g) => <FormatsCell g={g} />, cellTitle: (g) => formatsTitle(g), sortValue: (g) => formatScore(g) },
    {
      id: 'status',
      header: 'Status',
      defaultWidth: 216,
      cellClassName: 'dl-status',
      label: false,
      render: (g) => {
        const e = live(g)
        if (e) return <QueueStatusCell entry={e} />
        const failed = g.state === 'failed' || g.state === 'import_failed'
        return <StatusCell word={GRAB_STATE_LABEL[g.state] ?? g.state} tone={GRAB_STATE_TONE[g.state] ?? 'muted'} percent={null} detail={{ text: g.message ?? '', error: failed }} />
      },
      cellTitle: (g) => g.message ?? live(g)?.client_error ?? live(g)?.live?.message ?? undefined,
      sortValue: (g) => grabStatus(g, live(g)),
    },
    { ...GRABBED_COLUMN },
    {
      ...ACT_COLUMN,
      defaultWidth: 164,
      render: (g) => {
        const e = live(g)
        return e ? <QueueActions entry={e} onRemove={removal.ask} /> : null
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
          className="dl-table dt-flat"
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

/** The pill tone of a finished download. */
const RESULT_TONE: Record<string, string> = {
  imported: 'positive',
  import_failed: 'negative',
  failed: 'negative',
  lost: 'warning',
  removed: 'neutral',
}

/** The Grabbed cell: the short date, then the client, faint. */
const GRABBED_COLUMN: DataTableColumn<Grab, 'when'> = {
  id: 'when',
  header: 'Grabbed',
  defaultWidth: 172,
  cellClassName: 'dl-when',
  label: false,
  render: (g) => (
    <>
      <span className="dl-t1 dl-date">{shortDate(g.created_at)}</span>
      <span className="dl-t2">{g.client_name}</span>
    </>
  ),
  cellTitle: (g) => when(g.created_at),
  sortValue: (g) => g.created_at,
}

type HistoryColumn = 'title' | 'episode' | 'quality' | 'formats' | 'result' | 'when'

/** The finished downloads, newest first, with a summary line over them. A button loads the older ones. */
export function HistoryPanel() {
  const historyQ = useHistory()
  const prefs = useTablePrefs(HISTORY_TABLE, [])
  const items: Grab[] = historyQ.data?.pages.flatMap((p) => p.items) ?? []
  const sum = historySummary(items)
  const columns: DataTableColumn<Grab, HistoryColumn>[] = [
    { ...TITLE_COLUMN, render: (g) => <TitleCell g={g} />, cellTitle: (g) => g.release_title, sortValue: (g) => targetTitle(g).toLowerCase() },
    { ...EPISODE_COLUMN, render: (g) => <EpisodeCell target={g.target} />, cellTitle: (g) => episodeLabel(g.target)?.sub, sortValue: (g) => episodeSort(g.target) },
    { ...QUALITY_COLUMN, render: (g) => <QualityCell quality={g.quality} />, cellTitle: (g) => g.quality ?? undefined, sortValue: (g) => g.quality ?? '' },
    { ...FORMATS_COLUMN, render: (g) => <FormatsCell g={g} />, cellTitle: (g) => formatsTitle(g), sortValue: (g) => formatScore(g) },
    {
      id: 'result',
      header: 'Result',
      defaultWidth: 200,
      cellClassName: 'dl-result',
      label: false,
      render: (g) => (
        <>
          <span className={`pill ${RESULT_TONE[g.state] ?? 'neutral'}`}>{RESULT_LABEL[g.state] ?? g.state}</span>
          {g.message && <span className="dl-t2">{g.message}</span>}
        </>
      ),
      cellTitle: (g) => g.message ?? undefined,
      sortValue: (g) => g.state,
    },
    GRABBED_COLUMN,
  ]
  return (
    <>
      {historyQ.isError && !historyQ.data ? (
        <ErrorPanel error={historyQ.error} title="Couldn't load the history" onRetry={() => void historyQ.refetch()} />
      ) : items.length === 0 && !historyQ.isPending ? (
        <EmptyState className="acq-empty">No download has finished yet.</EmptyState>
      ) : (
        <>
          {items.length > 0 && (
            <Summary>
              <Part n={sum.total}>{sum.total === 1 ? ' download' : ' downloads'}</Part>
              {sum.imported > 0 && <Part n={sum.imported}> imported</Part>}
              {sum.failed > 0 && <Part n={sum.failed}> failed</Part>}
              {sum.removed > 0 && <Part n={sum.removed}> removed</Part>}
              {sum.lost > 0 && <Part n={sum.lost}> lost</Part>}
            </Summary>
          )}
          <DataTable className="dl-table dt-flat" rows={items} columns={columns} rowKey={(g) => g.id} label="History" prefs={prefs} pageSize={50} loading={historyQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
        </>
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

/** A request's actions with their toasts: Approve, Search now, and Decline, which first asks for an optional reason
    (moss shows it to the user who asked). Render `dialog` once in the page. `busy` is the request whose action runs. */
export function useRequestActions() {
  const toast = useToast()
  const showError = useErrorToast()
  const act = useActOnRequest()
  const [declining, setDeclining] = useState<TitleRequest>()
  const [reason, setReason] = useState('')
  const run = (r: TitleRequest, action: RequestAction, why?: string) =>
    act.mutate(
      { requestId: r.id, action, reason: why },
      {
        onSuccess: () => {
          if (action === 'decline') setDeclining(undefined)
          toast({ approve: 'Approved the request.', decline: 'Declined the request.', search: 'Search started.' }[action])
        },
        onError: (e) => {
          if (action === 'decline') setDeclining(undefined)
          showError(e, "Couldn't change the request")
        },
      },
    )
  const dialog = declining && (
    <ConfirmDialog
      tone="danger"
      layer="page"
      title="Decline the request?"
      confirmLabel="Decline"
      pendingLabel="Declining…"
      pending={act.isPending}
      onConfirm={() => run(declining, 'decline', reason.trim() || undefined)}
      onCancel={() => setDeclining(undefined)}
    >
      <p>{requestTitle(declining)}</p>
      <div className="confirm-option">
        <label htmlFor="rq-decline-reason">Reason</label>
        <TextInput id="rq-decline-reason" value={reason} maxLength={500} aria-describedby="rq-decline-hint" onChange={(e) => setReason(e.target.value)} />
        <span className="field-hint rq-decline-hint" id="rq-decline-hint">Optional. The user who asked sees it.</span>
      </div>
    </ConfirmDialog>
  )
  return {
    approve: (r: TitleRequest) => run(r, 'approve'),
    decline: (r: TitleRequest) => { setReason(''); setDeclining(r) },
    search: (r: TitleRequest) => run(r, 'search'),
    busy: act.isPending ? act.variables?.requestId : undefined,
    dialog,
  }
}

/** Every request in `states` (all of them, not a page), as a table with each request's actions. The Requests page's
    "See all" opens it. The approval queue alone (`pending`) lists the oldest first and leaves out the state and result
    columns; any other list shows them, with Search now and Cancel. */
export function RequestsPanel({ states, label }: { states: readonly RequestState[]; label: string }) {
  const toast = useToast()
  const showError = useErrorToast()
  const requestsQ = useRequests({ states })
  const librariesQ = useLibraries()
  const actions = useRequestActions()
  const cancel = useCancelRequest()
  const waiting = states.length === 1 && states[0] === 'pending'
  const prefs = useTablePrefs(waiting ? WAITING_TABLE : REQUESTS_TABLE, [])
  const [cancelling, setCancelling] = useState<TitleRequest>()
  const items = requestsQ.data?.items ?? []
  const libraryName = (id: string) => librariesQ.data?.items.find((l) => l.id === id)?.name ?? ''

  const columns: DataTableColumn<TitleRequest, RequestColumn>[] = [
    { id: 'what', header: 'Title', render: requestTitle, sortValue: requestTitle, defaultWidth: 320 },
    { id: 'by', header: 'Requested by', render: (r) => r.requested_by ?? '', sortValue: (r) => r.requested_by ?? '' },
    { id: 'library', header: 'Library', render: (r) => libraryName(r.library_id), sortValue: (r) => libraryName(r.library_id) },
    ...(waiting
      ? []
      : [
          { id: 'state', header: 'State', render: requestLabel, sortValue: requestLabel },
          { id: 'episodes', header: 'Episodes', render: (r: TitleRequest) => episodesLine(r), sortValue: (r: TitleRequest) => r.episodes_total ?? -1 },
          { id: 'reason', header: 'Last result', render: (r: TitleRequest) => r.reason ?? '', defaultWidth: 280 },
        ] satisfies DataTableColumn<TitleRequest, RequestColumn>[]),
    { id: 'when', header: 'Asked', render: (r) => when(r.created_at), sortValue: (r) => r.created_at },
    {
      id: 'actions',
      header: 'Actions',
      headerHidden: true,
      render: (r) => (
        <span className="acq-row-actions">
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => actions.approve(r)}>Approve</button>}
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => actions.decline(r)}>Decline</button>}
          {r.state === 'wanted' && <button type="button" className="btn text" onClick={() => actions.search(r)}>Search now</button>}
          {!waiting && (r.state === 'pending' || r.state === 'wanted' || r.state === 'grabbed') && (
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
        <EmptyState className="acq-empty">{waiting ? 'No request waits for approval.' : 'No request is in this list.'}</EmptyState>
      ) : (
        <DataTable
          rows={items}
          columns={columns}
          rowKey={(r) => r.id}
          label={label}
          prefs={prefs}
          pageSize={25}
          loading={requestsQ.isPending}
          initialSort={{ id: 'when', dir: waiting ? 'asc' : 'desc' }}
        />
      )}
      {actions.dialog}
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
