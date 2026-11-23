/* The Acquisition tabs for finding and fetching releases: indexers, download clients (with remote path
   mappings and each client's queue), interactive release search, activity (grabs and the blocklist) and
   requests. The rules that judge a release (profiles, formats, sizes, naming) are the other tabs. */
import { useState, type FormEvent } from 'react'
import { AddIcon, ApiError, ConfirmDialog, DownloadIcon, Drawer, ErrorPanel, PlayIcon, SkeletonBar, Surface, useErrorToast, useToast } from '@kow/shared'
import {
  canResume, indexerPause, kindInfo, useActOnRequest, useBlocklist, useCancelRequest, useClientItems, useClients, useDeleteBlocked, useDeleteMapping,
  useGrab, useGrabs, useIndexers, useMappings, useRequests, useResumeIndexer, useSaveMapping, useSearchReleases,
  type DownloadClient, type FoundRelease, type Indexer, type ReleaseSearchInput, type RequestAction, type TitleRequest,
} from '../api/acquisition'
import { useQualityProfiles } from '../api/quality'
import { ClientDrawer } from '../components/ClientDrawer'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { IndexerDrawer } from '../components/IndexerDrawer'
import { AddCard, SettingsCard } from '../components/SettingsCard'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { byName } from './acquisitionModel'
import './AcquisitionDownloads.css'

const SEARCH_TABLE = localStorageTablePrefs('kow.admin.acquisition.search.table')
const GRABS_TABLE = localStorageTablePrefs('kow.admin.acquisition.grabs.table')
const BLOCKED_TABLE = localStorageTablePrefs('kow.admin.acquisition.blocklist.table')
const REQUESTS_TABLE = localStorageTablePrefs('kow.admin.acquisition.requests.table')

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
        <IndexerDrawer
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
      <ul className="acq-cards" aria-label="Download clients">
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
                segments: [info.label, `Priority ${client.priority}`, client.enabled ? null : 'Off'],
              }}
            >
              <span className="card-chips">
                <span className="card-chip"><span className="card-chip-text">{info.protocol === 'usenet' ? 'Usenet' : 'Torrents'}</span></span>
                {client.on_demand && <span className="card-chip"><span className="card-chip-text">On demand</span></span>}
                {client.host && <span className="card-chip"><span className="card-chip-text">{client.host}{client.port ? `:${client.port}` : ''}</span></span>}
              </span>
            </SettingsCard>
          )
        })}
        <AddCard label="Add download client" icon={<AddIcon />} onPress={() => setOpen({})} />
      </ul>
      <MappingsSection />
      {open && (
        <ClientDrawer
          key={open.client?.id ?? 'new'}
          client={open.client}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
        />
      )}
      {queue && <QueueDrawer client={queue} onClose={() => setQueue(undefined)} />}
    </>
  )
}

/** One client's downloads in kownip's category, read live from the client. */
function QueueDrawer({ client, onClose }: { client: DownloadClient; onClose: () => void }) {
  const itemsQ = useClientItems(client.id)
  const items = itemsQ.data?.items ?? []
  return (
    <Drawer title={`Queue of ${client.name}`} onClose={onClose}>
      {itemsQ.isPending ? (
        <SkeletonBar width="80%" />
      ) : itemsQ.isError ? (
        <ErrorPanel error={itemsQ.error} title="Couldn't read the client" onRetry={() => void itemsQ.refetch()} />
      ) : items.length === 0 ? (
        <p className="acq-empty">No downloads in the {client.category} category.</p>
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
      { onSuccess: (made) => toast(`Sent ${made.release_title} to ${made.client_name}.`), onError: (e) => showError(e, "Couldn't grab the release") },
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
      <form className="acq-search-form" onSubmit={run} aria-label="Search for releases">
        <select aria-label="Kind" value={kind} onChange={(e) => setKind(e.target.value as ReleaseSearchInput['kind'])}>
          <option value="movie">Film</option>
          <option value="episode">Episode</option>
          <option value="text">Text</option>
        </select>
        <input aria-label="Title" placeholder="Title" value={title} onChange={(e) => setTitle(e.target.value)} />
        {kind === 'movie' && <input aria-label="Year" placeholder="Year" inputMode="numeric" value={year} onChange={(e) => setYear(e.target.value)} />}
        {kind === 'episode' && (
          <>
            <input aria-label="Season" placeholder="Season" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} />
            <input aria-label="Episode" placeholder="Episode" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} />
          </>
        )}
        {kind !== 'text' && <input aria-label="IMDb id" placeholder="IMDb id" value={imdb} onChange={(e) => setImdb(e.target.value)} />}
        <select aria-label="Quality profile" value={profileId} onChange={(e) => setProfile(e.target.value)}>
          {profiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
        </select>
        <button className="btn primary" type="submit" disabled={search.isPending || !profileId || (!title.trim() && !imdb.trim())}>
          {search.isPending ? 'Searching…' : 'Search'}
        </button>
      </form>
      {profiles.length === 0 && !profilesQ.isPending && <p className="acq-help">Add a quality profile first: it decides which releases are accepted.</p>}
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

// --- activity ----------------------------------------------------------------------

type GrabColumn = 'title' | 'client' | 'state' | 'size' | 'when'
type BlockColumn = 'title' | 'reason' | 'when' | 'remove'

/** What was sent to clients, and the releases that failed and are not grabbed again. */
export function ActivityPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const grabsQ = useGrabs()
  const blockedQ = useBlocklist()
  const unblock = useDeleteBlocked()
  const grabPrefs = useTablePrefs(GRABS_TABLE, [])
  const blockPrefs = useTablePrefs(BLOCKED_TABLE, [])
  const grabs = grabsQ.data?.items ?? []
  const blocked = blockedQ.data?.items ?? []

  const grabColumns: DataTableColumn<(typeof grabs)[number], GrabColumn>[] = [
    { id: 'title', header: 'Release', render: (g) => g.release_title, sortValue: (g) => g.release_title, defaultWidth: 420 },
    { id: 'client', header: 'Client', render: (g) => g.client_name, sortValue: (g) => g.client_name },
    { id: 'state', header: 'State', render: (g) => g.state, cellTitle: (g) => g.message ?? undefined, sortValue: (g) => g.state },
    { id: 'size', header: 'Size', numeric: true, render: (g) => bytes(g.size), sortValue: (g) => g.size ?? 0 },
    { id: 'when', header: 'Grabbed', render: (g) => when(g.created_at), sortValue: (g) => g.created_at },
  ]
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

  return (
    <div className="acq-activity">
      <h2>Grabs</h2>
      {grabsQ.isError && !grabsQ.data ? (
        <ErrorPanel error={grabsQ.error} title="Couldn't load the grabs" onRetry={() => void grabsQ.refetch()} />
      ) : grabs.length === 0 && !grabsQ.isPending ? (
        <p className="acq-empty">Nothing was sent to a download client yet.</p>
      ) : (
        <DataTable rows={grabs} columns={grabColumns} rowKey={(g) => g.id} label="Grabs" prefs={grabPrefs} pageSize={25} loading={grabsQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
      )}
      <h2>Blocklist</h2>
      {blockedQ.isError && !blockedQ.data ? (
        <ErrorPanel error={blockedQ.error} title="Couldn't load the blocklist" onRetry={() => void blockedQ.refetch()} />
      ) : blocked.length === 0 && !blockedQ.isPending ? (
        <p className="acq-empty">No release is blocked.</p>
      ) : (
        <DataTable rows={blocked} columns={blockColumns} rowKey={(b) => b.id} label="Blocklist" prefs={blockPrefs} pageSize={25} loading={blockedQ.isPending} />
      )}
    </div>
  )
}

// --- requests ----------------------------------------------------------------------

type RequestColumn = 'what' | 'state' | 'reason' | 'when' | 'actions'

const STATE_LABEL: Record<TitleRequest['state'], string> = {
  pending: 'Waits for approval',
  wanted: 'Searching',
  grabbed: 'Downloading',
  available: 'Available',
  declined: 'Declined',
  cancelled: 'Cancelled',
}

/** Every request: approve or decline the ones that wait, search a wanted one now, or cancel. */
export function RequestsPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const requestsQ = useRequests()
  const act = useActOnRequest()
  const cancel = useCancelRequest()
  const prefs = useTablePrefs(REQUESTS_TABLE, [])
  const [cancelling, setCancelling] = useState<TitleRequest>()
  const items = requestsQ.data?.items ?? []

  const run = (r: TitleRequest, action: RequestAction) =>
    act.mutate(
      { requestId: r.id, action },
      {
        onSuccess: (done) => toast(action === 'decline' ? 'Declined the request.' : `The request is ${STATE_LABEL[done.state].toLowerCase()}.`),
        onError: (e) => showError(e, "Couldn't change the request"),
      },
    )

  const columns: DataTableColumn<TitleRequest, RequestColumn>[] = [
    {
      id: 'what',
      header: 'Title',
      render: (r) => `${r.metadata_id}${r.season != null ? ` · season ${r.season}` : ''}${r.episodes.length ? ` · episodes ${r.episodes.join(', ')}` : ''}`,
      sortValue: (r) => r.metadata_id,
      defaultWidth: 320,
    },
    { id: 'state', header: 'State', render: (r) => STATE_LABEL[r.state], sortValue: (r) => r.state },
    { id: 'reason', header: 'Last result', render: (r) => r.reason ?? '', defaultWidth: 280 },
    { id: 'when', header: 'Asked', render: (r) => when(r.created_at), sortValue: (r) => r.created_at },
    {
      id: 'actions',
      header: 'Actions',
      headerHidden: true,
      render: (r) => (
        <span className="acq-row-actions">
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => run(r, 'approve')}>Approve</button>}
          {r.state === 'pending' && <button type="button" className="btn text" onClick={() => run(r, 'decline')}>Decline</button>}
          {r.state === 'wanted' && <button type="button" className="btn text" onClick={() => run(r, 'search')}>Search now</button>}
          {(r.state === 'pending' || r.state === 'wanted' || r.state === 'grabbed') && (
            <button type="button" className="btn text" onClick={() => setCancelling(r)}>Cancel</button>
          )}
        </span>
      ),
    },
  ]

  if (requestsQ.isError && !requestsQ.data) return <ErrorPanel error={requestsQ.error} title="Couldn't load the requests" onRetry={() => void requestsQ.refetch()} />
  return (
    <div className="acq-requests">
      {items.length === 0 && !requestsQ.isPending ? (
        <p className="acq-empty">Nobody asked for a title yet.</p>
      ) : (
        <DataTable rows={items} columns={columns} rowKey={(r) => r.id} label="Requests" prefs={prefs} pageSize={25} loading={requestsQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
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
