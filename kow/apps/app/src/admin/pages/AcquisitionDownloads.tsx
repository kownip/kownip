/* The requests and the request settings, for the Requests page. The other panels of the Requests, Releases and Download
   pages are in `acquisition/`: indexers and download clients (ConnectionPanels), release search (SearchPanel), the
   download queue, grabs, history and blocklist (QueuePanel, GrabsPanel, HistoryPanels), the shared rows and cells
   (DownloadCells, queueModel). The rules that judge a release (profiles, formats, sizes) are in ReleaseSettings. */
import { useState } from 'react'
import { ConfirmDialog, ErrorPanel, Surface, Switch, TextInput, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { Link } from '../router'
import { useLibraryProfiles, useSetLibraryProfile, useQualityProfiles } from '../api/queries/qualities'
import { useActOnRequest, useCancelRequest, useRequests, type RequestAction, type RequestState, type TitleRequest } from '../api/queries/requests'
import { usePatchSettings, useSettings } from '../api/queries/settings'
import { useLibraries } from '../api/queries/libraries'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { ADMIN_TABLES } from '../storageKeys'
import { episodesLine } from '../../title/acquisition'
import { requestDownloadsPath } from '../components/navItems'
import { byName } from './acquisitionModel'
import { settingsKey } from './settingsModel'
import './AcquisitionDownloads.css'
import { when } from './acquisition/queueModel'

const WAITING_TABLE = localStorageTablePrefs(ADMIN_TABLES.requestsWaiting)

const REQUESTS_TABLE = localStorageTablePrefs(ADMIN_TABLES.requestsAll)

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
