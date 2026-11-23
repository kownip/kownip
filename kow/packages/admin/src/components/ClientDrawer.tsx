import { useId, useState, type FormEvent } from 'react'
import { ApiError, ConfirmDialog, Drawer, Switch } from '@kow/shared'
import {
  CLIENT_KINDS, kindInfo, useDeleteClient, useSaveClient, useTestClient,
  type ClientKind, type DownloadClient, type DownloadClientInput, type DownloadClientTestResult,
} from '../api/acquisition'
import './ListPage.css'
import './AcquisitionForms.css'

interface ClientDrawerProps {
  /** The client being edited; omit to add one. */
  client?: DownloadClient
  onClose: () => void
  onSaved: (message: string) => void
}

interface Refusal { field?: string; text: string }

function refusalFor(error: unknown): Refusal {
  if (error instanceof ApiError) {
    const field = (error.details as { field?: string } | undefined)?.field
    return { field, text: error.message }
  }
  return { text: 'Could not save the download client.' }
}

/** Add or edit a download client: SABnzbd, NZBGet, qBittorrent, Transmission, Deluge, a blackhole folder pair, or one
    of kownip's own engines. The form shows the fields the kind uses. Test signs in and checks the output folders. */
export function ClientDrawer({ client, onClose, onSaved }: ClientDrawerProps) {
  const save = useSaveClient()
  const remove = useDeleteClient()
  const test = useTestClient()
  const ids = {
    name: useId(), kind: useId(), host: useId(), port: useId(), base: useId(), user: useId(), secret: useId(),
    category: useId(), priority: useId(), watch: useId(), done: useId(), ratio: useId(), minutes: useId(),
  }
  const [name, setName] = useState(client?.name ?? '')
  const [kind, setKind] = useState<ClientKind>(client?.kind ?? 'sabnzbd')
  const [host, setHost] = useState(client?.host ?? '')
  const [port, setPort] = useState(client?.port ? String(client.port) : '')
  const [tls, setTls] = useState(client?.use_tls ?? false)
  const [urlBase, setUrlBase] = useState(client?.url_base ?? '')
  const [username, setUsername] = useState(client?.username ?? '')
  const [secret, setSecret] = useState('')
  const [category, setCategory] = useState(client?.category ?? 'kownip')
  const [priority, setPriority] = useState(String(client?.priority ?? 1))
  const [enabled, setEnabled] = useState(client?.enabled ?? true)
  const [removeCompleted, setRemoveCompleted] = useState(client?.remove_completed ?? true)
  const [removeFailed, setRemoveFailed] = useState(client?.remove_failed ?? true)
  const [watch, setWatch] = useState(client?.watch_folder ?? '')
  const [done, setDone] = useState(client?.completed_folder ?? '')
  const [onDemand, setOnDemand] = useState(client?.on_demand ?? false)
  const [ratio, setRatio] = useState(client?.seed_ratio != null ? String(client.seed_ratio) : '')
  const [minutes, setMinutes] = useState(client?.seed_minutes != null ? String(client.seed_minutes) : '')
  const [refusal, setRefusal] = useState<Refusal>()
  const [result, setResult] = useState<DownloadClientTestResult>()
  const [deleting, setDeleting] = useState(false)
  const info = kindInfo(kind)
  const needsHost = !info.folders && kind !== 'torrent'

  const input = (): DownloadClientInput => ({
    name: name.trim(),
    kind,
    host: needsHost ? host.trim() : '',
    ...(needsHost && port ? { port: Number(port) } : {}),
    use_tls: tls,
    url_base: urlBase.trim(),
    username: username.trim(),
    // An empty secret on an edit keeps the stored one.
    ...(secret || !client ? { secret } : {}),
    category: category.trim() || 'kownip',
    priority: Number(priority) || 1,
    enabled,
    remove_completed: removeCompleted,
    remove_failed: removeFailed,
    watch_folder: info.folders ? watch.trim() : '',
    completed_folder: info.folders ? done.trim() : '',
    on_demand: info.builtin ? onDemand : false,
    ...(kind === 'torrent' && ratio ? { seed_ratio: Number(ratio) } : {}),
    ...(kind === 'torrent' && minutes ? { seed_minutes: Number(minutes) } : {}),
  })
  const edit = () => { setRefusal(undefined); setResult(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!name.trim()) return setRefusal({ field: 'name', text: 'Give the client a name.' })
    save.mutate(
      { client: input(), existing: client?.id },
      { onSuccess: (saved) => onSaved(client ? `Saved ${saved.name}.` : `Added ${saved.name}.`), onError: (e) => setRefusal(refusalFor(e)) },
    )
  }

  const runTest = () => {
    setRefusal(undefined)
    test.mutate({ ...input(), ...(client ? { id: client.id } : {}) }, { onSuccess: setResult, onError: (e) => setRefusal(refusalFor(e)) })
  }

  const errorOf = (field: string) => (refusal?.field === field ? refusal.text : undefined)
  const errorLine = (field: string) => errorOf(field) && <p className="form-error" role="alert">{errorOf(field)}</p>
  const title = client ? `Edit ${client.name}` : 'Add download client'

  return (
    <Drawer title={title} onClose={onClose}>
      <form className="edit-form acq-form" onSubmit={submit} aria-label={title}>
        <div className="field">
          <label htmlFor={ids.name}>Name</label>
          <input id={ids.name} value={name} maxLength={100} onChange={(e) => { setName(e.target.value); edit() }} data-autofocus="" />
          {errorLine('name')}
        </div>
        <div className="field">
          <label htmlFor={ids.kind}>Kind</label>
          <select id={ids.kind} value={kind} onChange={(e) => { setKind(e.target.value as ClientKind); edit() }}>
            {CLIENT_KINDS.map((k) => <option key={k.value} value={k.value}>{k.label} ({k.protocol === 'usenet' ? 'Usenet' : 'torrents'})</option>)}
          </select>
          {kind === 'usenet' && <span className="field-hint">The host, port, user name and password are your Usenet provider's.</span>}
          {kind === 'torrent' && <span className="field-hint">kownip runs this client itself. It starts when it is first used.</span>}
          {errorLine('kind')}
        </div>

        {needsHost && (
          <div className="acq-form-pair">
            <div className="field">
              <label htmlFor={ids.host}>Host</label>
              <input id={ids.host} value={host} spellCheck={false} autoCapitalize="none" onChange={(e) => { setHost(e.target.value); edit() }} />
              {errorLine('host')}
            </div>
            <div className="field">
              <label htmlFor={ids.port}>Port</label>
              <input id={ids.port} type="number" min={1} max={65535} value={port} placeholder={info.port ? String(info.port) : ''} onChange={(e) => { setPort(e.target.value); edit() }} />
              {errorLine('port')}
            </div>
          </div>
        )}
        {needsHost && <Switch label="Use TLS (https)" checked={tls} onChange={(on) => { setTls(on); edit() }} />}
        {needsHost && kind !== 'usenet' && (
          <div className="field">
            <label htmlFor={ids.base}>URL base</label>
            <input id={ids.base} value={urlBase} spellCheck={false} placeholder="/sabnzbd" onChange={(e) => { setUrlBase(e.target.value); edit() }} />
            <span className="field-hint">Only behind a reverse proxy.</span>
            {errorLine('url_base')}
          </div>
        )}
        {info.user && (
          <div className="field">
            <label htmlFor={ids.user}>User name</label>
            <input id={ids.user} value={username} autoComplete="off" autoCapitalize="none" onChange={(e) => { setUsername(e.target.value); edit() }} />
            {errorLine('username')}
          </div>
        )}
        {info.secret && (
          <div className="field">
            <label htmlFor={ids.secret}>{info.secret}</label>
            <input id={ids.secret} type="password" value={secret} autoComplete="off" placeholder={client?.secret_set ? 'Saved. Type a new one to replace it.' : ''} onChange={(e) => { setSecret(e.target.value); edit() }} />
            {errorLine('secret')}
          </div>
        )}
        {info.folders && (
          <>
            <div className="field">
              <label htmlFor={ids.watch}>Watch folder</label>
              <input id={ids.watch} value={watch} spellCheck={false} placeholder="/downloads/watch" onChange={(e) => { setWatch(e.target.value); edit() }} />
              <span className="field-hint">kownip writes the {info.protocol === 'usenet' ? '.nzb' : '.torrent'} file here. Use the path as the kownip server sees it.</span>
              {errorLine('watch_folder')}
            </div>
            <div className="field">
              <label htmlFor={ids.done}>Completed folder</label>
              <input id={ids.done} value={done} spellCheck={false} placeholder="/downloads/complete" onChange={(e) => { setDone(e.target.value); edit() }} />
              <span className="field-hint">Your client puts finished downloads here.</span>
              {errorLine('completed_folder')}
            </div>
          </>
        )}
        {info.builtin && (
          <>
            <Switch label="On demand" checked={onDemand} onChange={(on) => { setOnDemand(on); edit() }} />
            <span className="field-hint">
              {onDemand
                ? 'kownip does not download the release. It adds the files to the library and gets each part when it is played.'
                : 'kownip downloads the whole release, then adds it to the library.'}
            </span>
          </>
        )}
        {kind === 'torrent' && !onDemand && (
          <div className="acq-form-pair">
            <div className="field">
              <label htmlFor={ids.ratio}>Stop seeding at ratio</label>
              <input id={ids.ratio} type="number" min={0} max={1000} step="0.1" value={ratio} placeholder="Never" onChange={(e) => { setRatio(e.target.value); edit() }} />
              {errorLine('seed_ratio')}
            </div>
            <div className="field">
              <label htmlFor={ids.minutes}>Stop seeding after minutes</label>
              <input id={ids.minutes} type="number" min={0} value={minutes} placeholder="Never" onChange={(e) => { setMinutes(e.target.value); edit() }} />
              {errorLine('seed_minutes')}
            </div>
          </div>
        )}

        <div className="acq-form-pair">
          <div className="field">
            <label htmlFor={ids.category}>Category</label>
            <input id={ids.category} value={category} onChange={(e) => { setCategory(e.target.value); edit() }} />
            {errorLine('category')}
          </div>
          <div className="field">
            <label htmlFor={ids.priority}>Priority</label>
            <input id={ids.priority} type="number" min={1} max={50} value={priority} onChange={(e) => { setPriority(e.target.value); edit() }} />
            <span className="field-hint">1 is first among clients of one protocol.</span>
            {errorLine('priority')}
          </div>
        </div>
        <Switch label="Enabled" checked={enabled} onChange={(on) => { setEnabled(on); edit() }} />
        <Switch label="Remove completed downloads after import" checked={removeCompleted} onChange={(on) => { setRemoveCompleted(on); edit() }} />
        <Switch label="Remove failed downloads" checked={removeFailed} onChange={(on) => { setRemoveFailed(on); edit() }} />

        {result && (
          <div role="status">
            <p className={result.ok ? 'acq-test ok' : 'acq-test failed'}>
              {result.ok ? `Connected. Version ${result.version}.` : `The test failed: ${result.error?.message ?? 'no answer'}`}
            </p>
            {result.ok && (result.output_dirs?.length ?? 0) > 0 && (
              <ul className="acq-test-dirs">
                {result.output_dirs!.map((dir) => (
                  <li key={dir.remote}>
                    {dir.remote === dir.local ? dir.local : `${dir.remote} → ${dir.local}`}: {dir.readable ? 'kownip can read it' : 'kownip cannot read it; add a remote path mapping'}
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
        {refusal && !refusal.field && <p className="form-error" role="alert">{refusal.text}</p>}
        <div className="edit-actions">
          {client && <button className="btn danger" type="button" onClick={() => setDeleting(true)}>Delete</button>}
          <span className="acq-form-gap" />
          <button className="btn" type="button" onClick={runTest} disabled={test.isPending}>{test.isPending ? 'Testing…' : 'Test'}</button>
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={save.isPending}>{save.isPending ? 'Saving…' : 'Save'}</button>
        </div>
      </form>
      {deleting && client && (
        <ConfirmDialog
          tone="danger"
          layer="page"
          title={`Delete ${client.name}?`}
          confirmLabel="Delete"
          pendingLabel="Deleting…"
          pending={remove.isPending}
          onConfirm={() => remove.mutate(client.id, { onSuccess: () => onSaved(`Deleted ${client.name}.`), onError: (e) => { setDeleting(false); setRefusal(refusalFor(e)) } })}
          onCancel={() => setDeleting(false)}
        >
          <p>kownip stops sending releases to it. Nothing is removed from the client.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}
