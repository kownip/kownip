import { useEffect, useId, useRef, useState, type FormEvent } from 'react'
import { ApiError, Drawer, ExternalIcon, FolderIcon, KownipWordmark, Segmented, SettingsIcon } from '@kow/shared'
import { CLIENT_KINDS, clientEngineName, kindInfo, useCheckClientDependents, useDeleteClient, useSaveClient, useTestClient, type ClientDependents, type ClientKind, type DependentsChoice, type DownloadClient, type DownloadClientInput, type DownloadClientTestResult } from '../api/queries/downloadClients'
import { ClientDependentsDialog, dependentsOf, hasDependents, type DependentsAction } from './ClientDependentsDialog'
import { DEFAULT_CONNECTIONS, FAST_START_FIELDS, FastStartGroup, fastStartErrors, useFastStartFields } from './ClientFastStart'
import { Field, FormGroup, FormNotice, FormSections, ToggleList, ToggleRow, type FormSection } from './ModalForm'
import { ENGINE_DETAILS } from './downloadEngineDetails'
import './AcquisitionForms.css'

interface ClientModalProps {
  /** The client being edited; omit to add one. */
  client?: DownloadClient
  onClose: () => void
  onSaved: (message: string) => void
}

interface Refusal { field?: string; text: string }

type Protocol = 'torrent' | 'usenet'
/** The Usenet engine's article check: every article, or about 5 %. */
type Verify = NonNullable<DownloadClientInput['verify']>
/** The Usenet engine's action when a health check finds missing articles twice. */
type OnUnhealthy = NonNullable<DownloadClientInput['on_unhealthy']>
/** Whether a broken Usenet file is first rebuilt from the release's PAR2 files. */
type Repair = NonNullable<DownloadClientInput['repair']>
/** What kownip does when a finished download cannot be imported: wait for an admin, or search for another release. */
type OnImportFailure = NonNullable<DownloadClientInput['on_import_failure']>
/** The engine choice: a client kind, or kownip's on-demand engine (the built-in kind of the protocol, `on_demand`). */
type Engine = ClientKind | 'on_demand'

/** What each engine does, in one line. */
const ENGINE_ABOUT: Partial<Record<Engine, string>> = {
  usenet_blackhole: 'kownip writes the .nzb file to a folder that another program watches.',
  torrent_blackhole: 'kownip writes the .torrent file to a folder that another program watches.',
}

const NATIVE_DETAILS = {
  torrent: {
    engineAbout: 'The kownip server downloads the full torrent from peers. When the download finishes, the server imports the media files into your library.',
    davAbout: 'The kownip server adds a stream link to your library after it reads the torrent metadata. When you play or seek, it fetches the required pieces from peers.',
    project: 'librqbit',
    url: 'https://github.com/ikatson/rqbit',
    technology: 'a Rust BitTorrent library that finds peers, downloads pieces, and checks them against the torrent’s hashes.',
    storage: 'The kownip server saves the .torrent metadata and stream links. Playback can leave downloaded pieces on disk for reuse.',
  },
  usenet: {
    engineAbout: 'The kownip server reads the .nzb and downloads the full release from your Usenet provider. When the download finishes, the server imports the media files into your library.',
    davAbout: 'The kownip server reads the .nzb and checks the file layout before adding stream links to your library. Playback fetches the required articles from your Usenet provider.',
    project: 'InfiniDysk',
    url: 'https://github.com/infinidysk/infinidysk',
    technology: 'a set of Rust libraries that read NZBs, map Usenet articles to files, and fetch articles from your provider over NNTP.',
    storage: 'The kownip server saves the .nzb, file layout, and stream links. During playback, it buffers the articles in memory. The media stays with your Usenet provider as Usenet articles.',
  },
}

/** What the engine is: what an engine does, for the Engine heading on the settings step. */
const ENGINE_WHAT = 'The program that downloads the releases kownip picks.'

function enginesFor(protocol: Protocol): { native: Engine[]; external: Engine[] } {
  const kinds = CLIENT_KINDS.filter((kind) => kind.protocol === protocol)
  return {
    native: [...kinds.filter((kind) => kind.builtin).map((kind) => kind.value), 'on_demand'],
    external: kinds.filter((kind) => !kind.builtin).map((kind) => kind.value),
  }
}

function EngineLogo({ engine, size }: { engine: Engine; size: 'sm' | 'md' | 'lg' }) {
  const onDemand = engine === 'on_demand'
  const native = onDemand ? 'dav' : kindInfo(engine).builtin ? 'engine' : undefined
  const logo = onDemand ? undefined : ENGINE_DETAILS[engine]?.logo
  return (
    <span className="acq-logo" data-size={size} data-native={native} aria-hidden="true">
      {native ? <span className="acq-native-mark" /> : logo ? <img src={logo} alt="" /> : <FolderIcon />}
    </span>
  )
}

function needsOf(kind: ClientKind): string[] {
  const details = ENGINE_DETAILS[kind]
  if (details) return [`Install and run ${kindInfo(kind).label} yourself.`, ...details.needs]
  if (kind === 'usenet') return ["Your provider's host and port", 'Your provider user name and password']
  if (kindInfo(kind).folders) {
    return [
      'Install and run a separate download client that supports a watch folder.',
      'A watch folder the other program reads',
      'The folder it puts finished downloads in',
    ]
  }
  return []
}

type SectionKey = 'connection' | 'faststart' | 'downloads' | 'cleanup'
/** The section of each field moss can refuse, so a refusal opens it. Name, kind and engine are always in view. */
const SECTION_OF: Record<string, SectionKey> = {
  host: 'connection', port: 'connection', url_base: 'connection', username: 'connection', secret: 'connection',
  watch_folder: 'connection', completed_folder: 'connection', connections: 'connection', verify: 'connection',
  on_unhealthy: 'connection', repair: 'connection',
  on_import_failure: 'cleanup', redownload_failed: 'cleanup',
  category: 'downloads', priority: 'downloads', seed_ratio: 'downloads', seed_minutes: 'downloads',
  ...Object.fromEntries(FAST_START_FIELDS.map((field) => [field, 'faststart'])),
}

/** What a test says about a folder the client reports; a built-in engine runs inside kownip, so a path mapping never applies to it. */
export function folderNote(readable: boolean, builtin: boolean): string {
  if (readable) return 'kownip can read it'
  return builtin ? 'kownip cannot open its own download folder; check the disk and folder permissions' : 'kownip cannot read it; add a remote path mapping'
}

function refusalFor(error: unknown): Refusal {
  if (error instanceof ApiError) {
    const field = (error.details as { field?: string } | undefined)?.field
    return { field, text: error.message }
  }
  return { text: 'Could not save the download client.' }
}

/** Add or edit a download client, in two steps. First the engine: Kind is Torrent or Usenet; Engine is kownip's own
    engine, its on-demand engine, or another program (SABnzbd, NZBGet, qBittorrent, Transmission, Deluge, a blackhole
    folder pair). Then its settings: the fields the engine uses. Test signs in and checks the output folders. */
export function ClientModal({ client, onClose, onSaved }: ClientModalProps) {
  const save = useSaveClient()
  const remove = useDeleteClient()
  const test = useTestClient()
  const check = useCheckClientDependents()
  const formId = useId()
  // Add: pick the engine, then set it up. Edit: open on the settings; the gear goes back to the engines.
  const [step, setStep] = useState<'engine' | 'settings'>(client ? 'settings' : 'engine')
  const [moved, setMoved] = useState<'forward' | 'back'>()
  // A new client's name is its engine's name until the user types one.
  const [name, setName] = useState(client?.name)
  const [protocol, setProtocol] = useState<Protocol>(client ? kindInfo(client.kind).protocol : 'torrent')
  const [engine, setEngine] = useState<Engine>(client ? (client.on_demand ? 'on_demand' : client.kind) : 'torrent')
  // On demand is kownip's own engine of the protocol with `on_demand` set.
  const onDemand = engine === 'on_demand'
  const kind: ClientKind = onDemand ? protocol : engine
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
  const [onImportFailure, setOnImportFailure] = useState<OnImportFailure>(client?.on_import_failure ?? 'wait')
  const [redownloadFailed, setRedownloadFailed] = useState(client?.redownload_failed ?? true)
  const [watch, setWatch] = useState(client?.watch_folder ?? '')
  const [done, setDone] = useState(client?.completed_folder ?? '')
  const [ratio, setRatio] = useState(client?.seed_ratio != null ? String(client.seed_ratio) : '')
  const [minutes, setMinutes] = useState(client?.seed_minutes != null ? String(client.seed_minutes) : '')
  const [connections, setConnections] = useState(client?.connections != null ? String(client.connections) : '')
  // A client saved before the setting (null or missing) checks every article.
  const [verify, setVerify] = useState<Verify>(client?.verify ?? 'full')
  // The same for the health check settings: null or missing is moss's default.
  const [onUnhealthy, setOnUnhealthy] = useState<OnUnhealthy>(client?.on_unhealthy ?? 'research')
  const [repair, setRepair] = useState<Repair>(client?.repair ?? 'on')
  const fastStart = useFastStartFields(client)
  const [refusal, setRefusal] = useState<Refusal>()
  const [result, setResult] = useState<DownloadClientTestResult>()
  // Whether the engine the test ran against is built in (the form may change after).
  const [testedOwn, setTestedOwn] = useState(false)
  // The delete or save waiting for a confirm, with what would lose its source. Its counts come from the dependents
  // check before the request, or from a 409 when they changed in between.
  const [asking, setAsking] = useState<{ action: DependentsAction; counts: ClientDependents }>()
  const [checking, setChecking] = useState<DependentsAction>()
  // Empty: the first section shows (Connection when the engine has one), until a tab is picked.
  const [section, setSection] = useState('')
  const info = kindInfo(kind)
  const engineName = (choice: Engine) => clientEngineName(choice === 'on_demand' ? protocol : choice, choice === 'on_demand')
  const defaultName = engineName(engine)
  const needsHost = !info.folders && kind !== 'torrent'

  const input = (): DownloadClientInput => ({
    name: name?.trim() || defaultName,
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
    on_import_failure: onImportFailure,
    redownload_failed: redownloadFailed,
    watch_folder: info.folders ? watch.trim() : '',
    completed_folder: info.folders ? done.trim() : '',
    on_demand: onDemand,
    ...(kind === 'torrent' && ratio ? { seed_ratio: Number(ratio) } : {}),
    ...(kind === 'torrent' && minutes ? { seed_minutes: Number(minutes) } : {}),
    // Usenet only; left out, moss opens 8.
    ...(kind === 'usenet' && connections ? { connections: Number(connections) } : {}),
    ...(kind === 'usenet' ? { verify, on_unhealthy: onUnhealthy, repair, ...fastStart.body() } : {}),
  })
  const effectiveConnections = Number(connections) || DEFAULT_CONNECTIONS
  const fastStartError = kind === 'usenet' ? Object.entries(fastStartErrors(fastStart, effectiveConnections))[0] : undefined
  const edit = () => { setRefusal(undefined); setResult(undefined) }

  /** Shows a refusal, and opens the section of its field. */
  const refuse = (next: Refusal) => {
    setRefusal(next)
    const key = next.field ? SECTION_OF[next.field] : undefined
    if (key) setSection(`${formId}-${key}`)
    if (next.field) setStep('settings')
  }

  /** Moves to a step; the step that comes in takes the focus (Drawer gave it to the first step on open). */
  const go = (next: 'engine' | 'settings') => {
    setMoved(next === 'settings' ? 'forward' : 'back')
    setStep(next)
  }
  const stepRef = useRef<HTMLDivElement>(null)
  const detailsRef = useRef<HTMLElement>(null)
  useEffect(() => {
    if (detailsRef.current) detailsRef.current.scrollTop = 0
  }, [engine, protocol])

  useEffect(() => {
    if (!moved) return
    const body = stepRef.current?.closest('.drawer-body')
    if (body) body.scrollTop = 0
    stepRef.current?.querySelector<HTMLElement>('[data-step-focus]')?.focus()
  }, [step, moved])

  /** A refused delete or save: a 409 `client_has_dependents` asks about the files; anything else shows the refusal. */
  const refused = (action: DependentsAction) => (e: unknown) => {
    const counts = dependentsOf(e)
    if (counts) return setAsking({ action, counts })
    setAsking(undefined)
    refuse(refusalFor(e))
  }
  const again = (choice?: DependentsChoice) => (choice === 'redownload' ? ' kownip removes its files and searches for them again.' : '')

  const runSave = (dependents?: DependentsChoice) => save.mutate(
    { client: input(), existing: client?.id, dependents },
    { onSuccess: (saved) => onSaved(client ? `Saved ${saved.name}.${again(dependents)}` : `Added ${saved.name}.`), onError: refused('save') },
  )
  const runDelete = (dependents?: DependentsChoice) => {
    if (!client) return
    remove.mutate({ client: client.id, dependents }, { onSuccess: () => onSaved(`Deleted ${client.name}.${again(dependents)}`), onError: refused('delete') })
  }

  /** Asks moss what would lose its source, then confirms. A delete always confirms; a save confirms only when
      something depends on the client, and else saves at once. */
  const confirmAfterCheck = (action: DependentsAction) => {
    if (!client) return
    setRefusal(undefined)
    setChecking(action)
    check.mutate(client.id, {
      onSuccess: (counts) => (action === 'save' && !hasDependents(counts) ? runSave() : setAsking({ action, counts })),
      onError: (e) => refuse(refusalFor(e)),
      onSettled: () => setChecking(undefined),
    })
  }

  // A save takes a source away from library files when a built-in client changes kind, or a Usenet engine changes
  // its provider (host, port or user name). Moss decides; this only says when to ask it first.
  const takesSource = !!client && !!kindInfo(client.kind).builtin && (kind !== client.kind
    || (kind === 'usenet' && (host.trim() !== (client.host ?? '') || port !== (client.port ? String(client.port) : '') || username.trim() !== (client.username ?? ''))))

  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (step === 'engine') {
      setSection('')
      go('settings')
      return
    }
    // moss refuses these too; open the section and keep the form.
    if (fastStartError) {
      setSection(`${formId}-faststart`)
      return
    }
    if (takesSource) confirmAfterCheck('save')
    else runSave()
  }

  const runTest = () => {
    setRefusal(undefined)
    const testedKind = onDemand || !!info.builtin
    test.mutate({ ...input(), ...(client ? { id: client.id } : {}) }, { onSuccess: (r) => { setResult(r); setTestedOwn(testedKind) }, onError: (e) => refuse(refusalFor(e)) })
  }

  const errorOf = (field: string) => (refusal?.field === field ? refusal.text : undefined)
  const title = client ? `Edit ${client.name}` : 'Add Download Client'
  // Identifiers and paths: no capitals, corrections or spell check added by the keyboard.
  const plain = { autoCapitalize: 'none', autoCorrect: 'off', spellCheck: false } as const
  const dirs = result?.ok ? result.output_dirs ?? [] : []

  const notice = result
    ? <FormNotice tone={!result.ok ? 'negative' : dirs.some((d) => !d.readable) ? 'warning' : 'positive'}>
        <span>{result.ok ? `Connected. Version ${result.version}.` : `The test failed: ${result.error?.message ?? 'no answer'}`}</span>
        {dirs.length > 0 && (
          <ul>
            {dirs.map((dir) => (
              <li key={dir.remote}>
                {dir.remote === dir.local ? dir.local : `${dir.remote} → ${dir.local}`}: {folderNote(dir.readable, testedOwn)}
              </li>
            ))}
          </ul>
        )}
      </FormNotice>
    : refusal && !refusal.field && <FormNotice tone="negative">{refusal.text}</FormNotice>

  const footer = step === 'engine' ? (
    <>
      {client && <button className="btn drawer-foot-start" type="button" onClick={() => go('settings')}>Back</button>}
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId}>Next</button>
    </>
  ) : (
    <>
      {notice}
      {client
        ? <button className="btn danger drawer-foot-start" type="button" onClick={() => confirmAfterCheck('delete')} disabled={!!checking}>{checking === 'delete' ? 'Checking…' : 'Delete'}</button>
        : <button className="btn drawer-foot-start" type="button" onClick={() => go('engine')}>Back</button>}
      <button className="btn" type="button" onClick={runTest} disabled={test.isPending}>{test.isPending ? 'Testing…' : 'Test'}</button>
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId} disabled={save.isPending || !!checking}>{save.isPending ? 'Saving…' : checking === 'save' ? 'Checking…' : 'Save'}</button>
    </>
  )

  // A new kind keeps the on-demand engine, else starts on kownip's own engine of that kind.
  const chooseProtocol = (next: string) => {
    setProtocol(next as Protocol)
    if (!onDemand) setEngine(next as ClientKind)
    edit()
  }
  const engines = enginesFor(protocol)
  const website = onDemand ? undefined : info.url
  const hasConnection = needsHost || info.user || !!info.secret || !!info.folders
  const connectionLead = kind === 'usenet'
    ? "The host, port, user name and password are your Usenet provider's."
    : info.folders ? 'The folders kownip and the other program share.' : 'Where kownip finds the program.'
  const protocolName = protocol === 'usenet' ? 'Usenet' : 'Torrent'
  const own = onDemand || !!info.builtin
  const detailsTitleId = `${formId}-engine-title`
  const kindLine = `${protocolName} · ${own ? 'Built into kownip' : info.folders ? 'A folder another program watches' : 'External Installation'}`
  const details = onDemand ? undefined : ENGINE_DETAILS[kind]
  const nativeDetails = own ? NATIVE_DETAILS[protocol] : undefined
  const about = nativeDetails ? (onDemand ? nativeDetails.davAbout : nativeDetails.engineAbout) : details?.about ?? ENGINE_ABOUT[engine]
  const needs = needsOf(kind)
  const nameId = `${formId}-name`
  const listId = `${formId}-engines`

  const row = (option: Engine) => (
    <label key={option} className="acq-pick-row">
      <input type="radio" name={`${formId}-engine`} value={option} checked={engine === option}
        data-autofocus={engine === option ? '' : undefined} data-step-focus={engine === option ? '' : undefined}
        onChange={() => { setEngine(option); edit() }} />
      <EngineLogo engine={option} size="sm" />
      <span className="acq-pick-name">{engineName(option)}</span>
    </label>
  )

  const engineHeader = (
    <>
      <EngineLogo engine={engine} size="lg" />
      <div className="acq-pick-title">
        <h3 id={detailsTitleId} aria-label={own ? `kownip ${defaultName}` : undefined}>
          {own && <KownipWordmark className="acq-pick-wordmark" aria-hidden="true" />}
          {defaultName}
          {website && <ExternalIcon className="acq-pick-external" aria-hidden="true" />}
        </h3>
        <span>{kindLine}</span>
      </div>
    </>
  )

  // Step one: the engines of the kind at the left, the chosen one at the right.
  const pick = (
    <div className="acq-pick">
      <div className="acq-pick-side">
        <Segmented label="Kind" options={['torrent', 'usenet']} labels={{ torrent: 'Torrent', usenet: 'Usenet' }} value={protocol} onChange={chooseProtocol} />
        <div className="acq-pick-list" role="radiogroup" aria-labelledby={`${listId}-label`}>
          <span className="acq-visually-hidden" id={`${listId}-label`}>Engine</span>
          <div className="acq-pick-options" role="group" aria-labelledby={`${listId}-native`}>
            <span className="acq-pick-group" id={`${listId}-native`}>Native</span>
            {engines.native.map(row)}
          </div>
          <div className="acq-pick-options" role="group" aria-labelledby={`${listId}-external`}>
            <span className="acq-pick-group" id={`${listId}-external`}>External {protocolName} Engines</span>
            {engines.external.map(row)}
          </div>
        </div>
      </div>
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- Focus lets keyboard users scroll the details. */}
      <section ref={detailsRef} className="acq-pick-body" aria-labelledby={detailsTitleId} aria-live="polite" tabIndex={0}>
        {website ? (
          <a className="acq-pick-header" href={website} target="_blank" rel="noreferrer" aria-label={`Open the ${info.label} website`}>
            {engineHeader}
          </a>
        ) : <div className="acq-pick-header">{engineHeader}</div>}
        <p className="acq-pick-about">{about}</p>
        {details && (
          <ul className="acq-pick-features">
            {details.features.map(({ title, text, icon: FeatureIcon }) => (
              <li key={title}>
                <FeatureIcon aria-hidden="true" />
                <div>
                  <h4>{title}</h4>
                  <p>{text}</p>
                </div>
              </li>
            ))}
          </ul>
        )}
        {nativeDetails && (
          <div className="acq-pick-section">
            <h4>Technology</h4>
            <p>Built with <a href={nativeDetails.url} target="_blank" rel="noreferrer">{nativeDetails.project}</a>, {nativeDetails.technology}</p>
          </div>
        )}
        {onDemand && nativeDetails && (
          <div className="acq-pick-section">
            <h4>What stays on disk</h4>
            <p>{nativeDetails.storage}</p>
          </div>
        )}
        <div className="acq-pick-section">
          <h4>To set it up</h4>
          {needs.length > 0
            ? <ul>{needs.map((need) => <li key={need}>{need}</li>)}</ul>
            : <p>Nothing. It works as it is.</p>}
        </div>
        {website && (
          <a className="acq-pick-credits" href={`${import.meta.env.BASE_URL}third-party/engine-icons/NOTICE.txt`} target="_blank" rel="noreferrer">
            Icon credits
          </a>
        )}
      </section>
    </div>
  )

  // Step two: the Engine heading and the chosen engine above the sections; the name above the body.
  const aside = (
    <div className="acq-engine">
      <div className="acq-engine-text">
        <h3 className="acq-engine-title" tabIndex={-1} data-autofocus="" data-step-focus="">Engine</h3>
        <p className="acq-engine-what">{ENGINE_WHAT}</p>
      </div>
      <div className="acq-engine-card">
        <EngineLogo engine={engine} size="md" />
        <span className="acq-engine-card-text">
          <span className="acq-engine-name">{engineName(engine)}</span>
          <span className="acq-engine-kind">{protocolName}</span>
        </span>
        <button type="button" className="acq-engine-change" aria-label="Change engine" title="Change engine" onClick={() => go('engine')}>
          <SettingsIcon aria-hidden="true" />
        </button>
      </div>
      {errorOf('kind') && <span className="mform-error" role="alert">{errorOf('kind')}</span>}
    </div>
  )
  const head = (
    <div className="acq-name">
      <label className="acq-visually-hidden" htmlFor={nameId}>Name</label>
      <input id={nameId} className="acq-name-input" value={name ?? defaultName} maxLength={100} placeholder={defaultName} autoComplete="off"
        aria-invalid={errorOf('name') ? true : undefined} aria-describedby={errorOf('name') ? `${nameId}-error` : undefined}
        onChange={(e) => { setName(e.target.value); edit() }} />
      {errorOf('name') && <span id={`${nameId}-error`} className="mform-error" role="alert">{errorOf('name')}</span>}
    </div>
  )
  const groups = {
    connection: (
      <FormGroup title={info.folders ? 'Folders' : 'Connection'} lead={connectionLead}>
        {needsHost && (
          <>
            <Field label="Host" error={errorOf('host')}>
              <input value={host} {...plain} onChange={(e) => { setHost(e.target.value); edit() }} />
            </Field>
            <Field label="Port" error={errorOf('port')}>
              <input type="number" min={1} max={65535} value={port} placeholder={info.port ? String(info.port) : ''} onChange={(e) => { setPort(e.target.value); edit() }} />
            </Field>
          </>
        )}
        {kind === 'usenet' && (
          <Field label="Connections" hint="Match your provider's plan." error={errorOf('connections')}>
            <input type="number" min={1} max={100} value={connections} placeholder="8" onChange={(e) => { setConnections(e.target.value); edit() }} />
          </Field>
        )}
        {kind === 'usenet' && (
          <Field label="Article check" wide hint="Before a release is added, check that its articles exist on the server. Every article is slower but finds more broken releases." error={errorOf('verify')}>
            <select value={verify} onChange={(e) => { setVerify(e.target.value as Verify); edit() }}>
              <option value="full">Every article</option>
              <option value="sample">A sample (5 %)</option>
            </select>
          </Field>
        )}
        {kind === 'usenet' && (
          <Field label="When a file is broken" wide hint="Health checks look for missing articles after a file is added. This happens when a missing article is found twice." error={errorOf('on_unhealthy')}>
            <select value={onUnhealthy} onChange={(e) => { setOnUnhealthy(e.target.value as OnUnhealthy); edit() }}>
              <option value="research">Search for another release</option>
              <option value="remove">Remove the file</option>
              <option value="nothing">Do nothing</option>
            </select>
          </Field>
        )}
        {kind === 'usenet' && (
          <Field label="PAR2 repair" wide hint="Rebuild missing articles from the release's PAR2 files. This reads the whole release once." error={errorOf('repair')}>
            <select value={repair} onChange={(e) => { setRepair(e.target.value as Repair); edit() }}>
              <option value="on">On</option>
              <option value="off">Off</option>
            </select>
          </Field>
        )}
        {needsHost && kind !== 'usenet' && (
          <Field label="URL base" wide hint="Only behind a reverse proxy." error={errorOf('url_base')}>
            <input value={urlBase} {...plain} placeholder={`/${kind}`} onChange={(e) => { setUrlBase(e.target.value); edit() }} />
          </Field>
        )}
        {info.user && (
          <Field label="User name" error={errorOf('username')}>
            <input value={username} autoComplete="off" {...plain} onChange={(e) => { setUsername(e.target.value); edit() }} />
          </Field>
        )}
        {info.secret && (
          <Field label={info.secret} error={errorOf('secret')}>
            <input type="password" value={secret} autoComplete="off" placeholder={client?.secret_set ? 'Saved. Type to replace.' : ''} onChange={(e) => { setSecret(e.target.value); edit() }} />
          </Field>
        )}
        {info.folders && (
          <>
            <Field label="Watch folder" wide hint={`kownip writes the ${info.protocol === 'usenet' ? '.nzb' : '.torrent'} file here. Use the path as the kownip server sees it.`} error={errorOf('watch_folder')}>
              <input value={watch} {...plain} placeholder="/downloads/watch" onChange={(e) => { setWatch(e.target.value); edit() }} />
            </Field>
            <Field label="Completed folder" wide hint="Your client puts finished downloads here." error={errorOf('completed_folder')}>
              <input value={done} {...plain} placeholder="/downloads/complete" onChange={(e) => { setDone(e.target.value); edit() }} />
            </Field>
          </>
        )}
        {needsHost && (
          <ToggleList>
            <ToggleRow label="Use TLS (https)" checked={tls} onChange={(on) => { setTls(on); edit() }} />
          </ToggleList>
        )}
      </FormGroup>
    ),
    faststart: (
      <FastStartGroup fields={fastStart} client={client?.kind === 'usenet' ? client : undefined} connections={effectiveConnections} errorOf={errorOf} onEdit={edit} />
    ),
    downloads: (
      <FormGroup title="Downloads" lead="How kownip labels and orders what it sends.">
        <ToggleList>
          <ToggleRow label="Enabled" hint="kownip sends releases only to an enabled client." checked={enabled} onChange={(on) => { setEnabled(on); edit() }} />
        </ToggleList>
        <Field label="Category" error={errorOf('category')}>
          <input value={category} {...plain} onChange={(e) => { setCategory(e.target.value); edit() }} />
        </Field>
        <Field label="Priority" hint="1 is first among clients of one protocol." error={errorOf('priority')}>
          <input type="number" min={1} max={50} value={priority} onChange={(e) => { setPriority(e.target.value); edit() }} />
        </Field>
        {kind === 'torrent' && !onDemand && (
          <>
            <Field label="Stop seeding at ratio" error={errorOf('seed_ratio')}>
              <input type="number" min={0} max={1000} step="0.1" value={ratio} placeholder="Never" onChange={(e) => { setRatio(e.target.value); edit() }} />
            </Field>
            <Field label="Stop seeding after minutes" error={errorOf('seed_minutes')}>
              <input type="number" min={0} value={minutes} placeholder="Never" onChange={(e) => { setMinutes(e.target.value); edit() }} />
            </Field>
          </>
        )}
      </FormGroup>
    ),
    cleanup: (
      <FormGroup title="Cleanup" lead="What the client keeps after kownip is done with a download.">
        <ToggleList>
          <ToggleRow label="Remove completed downloads after import" checked={removeCompleted} onChange={(on) => { setRemoveCompleted(on); edit() }} />
          <ToggleRow label="Remove failed downloads" checked={removeFailed} onChange={(on) => { setRemoveFailed(on); edit() }} />
          <ToggleRow label="Search again after a failed download" hint="Block the release and look for another one, also for downloads that no request asked for." checked={redownloadFailed} onChange={(on) => { setRedownloadFailed(on); edit() }} />
        </ToggleList>
        {errorOf('redownload_failed') && <span className="mform-error" role="alert">{errorOf('redownload_failed')}</span>}
        <Field label="When an import fails" wide hint="Wait keeps the download until you retry the import or remove it. Search blocks this release and looks for another one." error={errorOf('on_import_failure')}>
          <select value={onImportFailure} onChange={(e) => { setOnImportFailure(e.target.value as OnImportFailure); edit() }}>
            <option value="wait">Wait for me</option>
            <option value="research">Search for another release</option>
          </select>
        </Field>
      </FormGroup>
    ),
  }
  const errorSection = refusal?.field ? SECTION_OF[refusal.field] : fastStartError ? 'faststart' : undefined
  const sections: FormSection[] = ([
    ...(hasConnection ? [['connection', info.folders ? 'Folders' : 'Connection'] as const] : []),
    ...(kind === 'usenet' ? [['faststart', 'Fast start'] as const] : []),
    ['downloads', 'Downloads'],
    ['cleanup', 'Cleanup'],
  ] as const).map(([key, title]) => ({ id: `${formId}-${key}`, title, invalid: errorSection === key, content: groups[key] }))

  return (
    <Drawer title={title} onClose={onClose} variant="modal" className="acq-form-modal acq-client-modal" footer={footer}>
      <form id={formId} className="mform" onSubmit={submit} aria-label={title}>
        <div ref={stepRef} key={step} className="acq-step" data-moved={moved}>
          {step === 'engine'
            ? pick
            : <FormSections label="Sections" sections={sections} value={section} onChange={setSection} aside={aside} head={head} />}
        </div>
      </form>
      {asking && client && (
        <ClientDependentsDialog
          action={asking.action}
          name={client.name}
          protocol={kindInfo(client.kind).protocol}
          counts={asking.counts}
          pending={asking.action === 'delete' ? remove.isPending : save.isPending}
          onChoose={asking.action === 'delete' ? runDelete : runSave}
          onCancel={() => setAsking(undefined)}
        />
      )}
    </Drawer>
  )
}
