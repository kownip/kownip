import { useState } from 'react'
import { ConfirmDialog, Slider } from '@kow/shared'
import { useClearFastStart, useFastStart, type DownloadClient, type DownloadClientInput } from '../api/queries/downloadClients'
import { gigabytes } from '../pages/acquisitionModel'
import { Field, FormGroup, ToggleList, ToggleRow } from './ModalForm'

const GB = 1_000_000_000
const MB = 1024 * 1024
/** moss opens this many connections when the field is empty. */
export const DEFAULT_CONNECTIONS = 8
/** The store size slider ends here when the free space is not known (a client not saved yet). */
const UNKNOWN_CEILING = 100 * GB
/** Below this head size, a player can reach Usenet when it opens a file. */
const SAFE_HEAD_MB = 16
/** moss's cap on download ahead and kept-open connections. */
const MAX_CONNECTIONS = 8

type FastStartBody = Pick<DownloadClientInput, 'fast_start' | 'fast_start_bytes' | 'fast_start_head_bytes' | 'fast_start_tail_bytes'
  | 'fast_start_max_age_days' | 'prefetch_continue' | 'prefetch_next_episode' | 'prefetch_hover' | 'prefetch_title_open'
  | 'prefetch_connections' | 'prefetch_hover_dwell_ms' | 'prefetch_per_minute' | 'idle_connections'>

/** The fields of the section, as moss names them; a refusal of one opens the section. */
export const FAST_START_FIELDS: (keyof FastStartBody)[] = ['fast_start', 'fast_start_bytes', 'fast_start_head_bytes', 'fast_start_tail_bytes',
  'fast_start_max_age_days', 'prefetch_continue', 'prefetch_next_episode', 'prefetch_hover', 'prefetch_title_open', 'prefetch_connections',
  'prefetch_hover_dwell_ms', 'prefetch_per_minute', 'idle_connections']

const numberText = (n: number | null | undefined) => (n != null ? String(n) : '')

/** The most moss takes with `connections` in all: download ahead leaves one for playback (a client with one
    connection may use it), and kept-open connections are some of the total. */
const maxPrefetch = (connections: number) => Math.min(Math.max(connections - 1, 1), MAX_CONNECTIONS)
const maxIdle = (connections: number) => Math.min(connections, MAX_CONNECTIONS)
/** What moss uses when the field is empty: 2, or fewer to fit. */
const fittedPrefetch = (connections: number) => Math.min(2, maxPrefetch(connections))
const fittedIdle = (connections: number) => Math.min(2, maxIdle(connections))

/** The state of the section. A client of another kind (or a new one) starts on moss's defaults. The connection
    counts may be empty: moss then fits its default to `connections`. */
export function useFastStartFields(client?: DownloadClient) {
  const [on, setOn] = useState(client?.fast_start ?? true)
  const [size, setSize] = useState(client?.fast_start_bytes ?? 20 * GB)
  const [headMb, setHeadMb] = useState(Math.round((client?.fast_start_head_bytes ?? 32 * MB) / MB))
  const [tailMb, setTailMb] = useState(Math.round((client?.fast_start_tail_bytes ?? 2 * MB) / MB))
  const [maxAge, setMaxAge] = useState(String(client?.fast_start_max_age_days ?? 0))
  const [continueOn, setContinueOn] = useState(client?.prefetch_continue ?? true)
  const [nextEpisode, setNextEpisode] = useState(client?.prefetch_next_episode ?? true)
  const [hover, setHover] = useState(client?.prefetch_hover ?? true)
  const [titleOpen, setTitleOpen] = useState(client?.prefetch_title_open ?? true)
  const [prefetch, setPrefetch] = useState(numberText(client?.prefetch_connections))
  const [idle, setIdle] = useState(numberText(client?.idle_connections))
  const [dwell, setDwell] = useState(String(client?.prefetch_hover_dwell_ms ?? 500))
  const [perMinute, setPerMinute] = useState(String(client?.prefetch_per_minute ?? 30))

  const body = (): FastStartBody => ({
    fast_start: on,
    fast_start_bytes: size,
    fast_start_head_bytes: headMb * MB,
    fast_start_tail_bytes: tailMb * MB,
    fast_start_max_age_days: Number(maxAge) || 0,
    prefetch_continue: continueOn,
    prefetch_next_episode: nextEpisode,
    prefetch_hover: hover,
    prefetch_title_open: titleOpen,
    ...(prefetch ? { prefetch_connections: Number(prefetch) } : {}),
    prefetch_hover_dwell_ms: Number(dwell) || 0,
    prefetch_per_minute: Number(perMinute) || 1,
    ...(idle ? { idle_connections: Number(idle) } : {}),
  })

  return {
    on, setOn, size, setSize, headMb, setHeadMb, tailMb, setTailMb, maxAge, setMaxAge, continueOn, setContinueOn,
    nextEpisode, setNextEpisode, hover, setHover, titleOpen, setTitleOpen, prefetch, setPrefetch, idle, setIdle,
    dwell, setDwell, perMinute, setPerMinute, body,
  }
}

export type FastStartFields = ReturnType<typeof useFastStartFields>

/** The connection counts that moss refuses, by field. The form checks them itself (the inputs have no `max`), so
    a refusal opens the section. */
export function fastStartErrors(f: FastStartFields, connections: number): Partial<Record<keyof FastStartBody, string>> {
  const errors: Partial<Record<keyof FastStartBody, string>> = {}
  const prefetch = Number(f.prefetch)
  if (f.prefetch && !(prefetch >= 1 && prefetch <= maxPrefetch(connections))) {
    errors.prefetch_connections = prefetch >= connections && connections > 1
      ? `Use fewer than the ${connections} connections.`
      : `Use 1 to ${maxPrefetch(connections)}.`
  }
  const idle = Number(f.idle)
  if (f.idle && !(idle >= 0 && idle <= maxIdle(connections))) {
    errors.idle_connections = idle > connections ? `Use no more than the ${connections} connections.` : `Use 0 to ${maxIdle(connections)}.`
  }
  return errors
}

/** The Fast start group of the built-in Usenet engine: keep the start and end of played files on the server, and
    download ahead what someone is likely to play. Off greys out the rest and keeps the values. */
export function FastStartGroup({ fields: f, client, connections, errorOf, onEdit }: {
  fields: FastStartFields
  /** The saved client: the usage line, Clear and the free space come from its store. */
  client?: DownloadClient
  /** The connections the client opens. */
  connections: number
  /** A refusal from moss for a field. */
  errorOf: (field: string) => string | undefined
  onEdit: () => void
}) {
  const stats = useFastStart(client?.id)
  const clear = useClearFastStart()
  const [advanced, setAdvanced] = useState(false)
  const [confirming, setConfirming] = useState(false)
  const off = !f.on
  const local = fastStartErrors(f, connections)
  const error = (field: keyof FastStartBody) => local[field] ?? errorOf(field)
  const change = <T,>(set: (value: T) => void) => (value: T) => { set(value); onEdit() }

  const ceiling = stats.data?.ceiling_bytes ?? UNKNOWN_CEILING
  const topGb = Math.max(1, Math.floor(Math.max(ceiling, f.size) / GB))
  const prefetchShown = f.prefetch ? Number(f.prefetch) : fittedPrefetch(connections)
  const idleShown = f.idle ? Number(f.idle) : fittedIdle(connections)
  const usage = stats.data
    && `${gigabytes(stats.data.bytes_used)} GB of ${gigabytes(stats.data.bytes_limit)} GB · ${stats.data.entries} ${stats.data.entries === 1 ? 'file' : 'files'} (${stats.data.ahead_entries} filled ahead)`

  const runClear = () => {
    if (!client) return
    clear.mutate(client.id, { onSettled: () => setConfirming(false) })
  }

  return (
    <>
      <FormGroup title="Fast start" lead="Keep the start and end of played files on this server, so playback starts without waiting for your provider.">
        <ToggleList>
          <ToggleRow label="Fast start" checked={f.on} onChange={change(f.setOn)} />
        </ToggleList>
        <div className="mform-wide acq-fast-slider">
          <Slider label="Store size" value={Math.round(f.size / GB)} min={1} max={topGb} format={(gb) => `${gb} GB`} disabled={off}
            onChange={(gb) => { f.setSize(gb * GB); onEdit() }} />
          {error('fast_start_bytes') && <span className="mform-error" role="alert">{error('fast_start_bytes')}</span>}
        </div>
        <Field label="Remove files not played for" hint="In days. 0 keeps them until the store needs the space." error={error('fast_start_max_age_days')}>
          <input type="number" min={0} max={365} value={f.maxAge} disabled={off} onChange={(e) => change(f.setMaxAge)(e.target.value)} />
        </Field>
        <ToggleList>
          <ToggleRow label="Download ahead Continue Watching" disabled={off} checked={f.continueOn} onChange={change(f.setContinueOn)} />
          <ToggleRow label="Download ahead the next episode" disabled={off} checked={f.nextEpisode} onChange={change(f.setNextEpisode)} />
          <ToggleRow label="Download ahead when the pointer rests on a title" disabled={off} checked={f.hover} onChange={change(f.setHover)} />
          <ToggleRow label="Download ahead when a title page opens" disabled={off} checked={f.titleOpen} onChange={change(f.setTitleOpen)} />
        </ToggleList>
        <Field label="Download ahead connections" error={error('prefetch_connections')}>
          <input type="number" value={f.prefetch} placeholder={String(fittedPrefetch(connections))} disabled={off}
            onChange={(e) => change(f.setPrefetch)(e.target.value)} />
        </Field>
        <Field label="Connections kept open" error={error('idle_connections')}>
          <input type="number" value={f.idle} placeholder={String(fittedIdle(connections))} disabled={off}
            onChange={(e) => change(f.setIdle)(e.target.value)} />
        </Field>
        <p className="mform-wide acq-fast-line" aria-live="polite" data-disabled={off || undefined}>
          {connections} total: up to {prefetchShown} for download ahead, {idleShown} kept open
        </p>
        {client && (
          <div className="mform-wide acq-fast-usage">
            <span aria-live="polite">{stats.isError ? 'Could not read the store.' : usage || 'Reading the store…'}</span>
            <button className="btn" type="button" onClick={() => setConfirming(true)} disabled={!stats.data || clear.isPending}>Clear</button>
          </div>
        )}
      </FormGroup>
      <FormGroup title="Advanced" fold={{ open: advanced, onToggle: () => setAdvanced((open) => !open) }}>
        <div className="mform-wide acq-fast-slider">
          <Slider label="Head size" value={f.headMb} min={4} max={256} format={(mb) => `${mb} MB`} disabled={off}
            onChange={(mb) => { f.setHeadMb(mb); onEdit() }} />
          {f.headMb < SAFE_HEAD_MB && <span className="mform-hint">Below {SAFE_HEAD_MB} MB, players may reach Usenet when opening a file.</span>}
          {error('fast_start_head_bytes') && <span className="mform-error" role="alert">{error('fast_start_head_bytes')}</span>}
        </div>
        <div className="mform-wide acq-fast-slider">
          <Slider label="Tail size" value={f.tailMb} min={0} max={32} format={(mb) => `${mb} MB`} disabled={off}
            onChange={(mb) => { f.setTailMb(mb); onEdit() }} />
          {error('fast_start_tail_bytes') && <span className="mform-error" role="alert">{error('fast_start_tail_bytes')}</span>}
        </div>
        <Field label="Pointer rest time" hint="In milliseconds, before download ahead starts." error={error('prefetch_hover_dwell_ms')}>
          <input type="number" min={0} max={3000} value={f.dwell} disabled={off} onChange={(e) => change(f.setDwell)(e.target.value)} />
        </Field>
        <Field label="Download ahead requests per minute" hint="For each user." error={error('prefetch_per_minute')}>
          <input type="number" min={1} max={300} value={f.perMinute} disabled={off} onChange={(e) => change(f.setPerMinute)(e.target.value)} />
        </Field>
      </FormGroup>
      {confirming && client && (
        <ConfirmDialog title="Clear the fast start store?" confirmLabel="Clear" tone="danger" pending={clear.isPending} pendingLabel="Clearing…"
          onConfirm={runClear} onCancel={() => setConfirming(false)}>
          kownip deletes the stored file starts and ends. Clients that use the same provider share this store. Playback reads from your provider until files are stored again.
        </ConfirmDialog>
      )}
    </>
  )
}
