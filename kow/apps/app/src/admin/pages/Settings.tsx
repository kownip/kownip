import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  ApiError,
  describeError,
  Segmented,
  Spotlight,
  Switch,
  TextInput,
  Panel,
  SettingsTabs,
  ResetIcon, ErrorPanel, isCommitEnter,
  PageHeader,
  SettingsArea,
  SettingsEmpty,
  SettingsGroup,
  SettingsRow,
  SettingsSection,
  useSettingSpotlight,
  useStored,
} from '@kow/shared'
import { type ServerSetting, type SettingValue, usePatchSettings, useSettings, useTranscodeHardware } from '../api/queries/settings'
import { SETTINGS_ADVANCED } from '../storageKeys'
import { useParams, useSearchParams } from 'react-router'
import { Navigate, useNavigate } from '../router'
import { ScheduleInput } from '../components/ScheduleInput'
import { DurationInput } from '../components/DurationInput'
import { LibrarySettingsToggle } from '../components/LibrarySettingsToggle'
import { SectionGear } from '../components/SectionNav'
import { NamingPanel } from '../components/NamingPanel'
import { SettingsToggle } from '../components/SettingsToggle'
import { APPS_PATH, JOBS_PATH, JOBS_SETTINGS, LIBRARY_PATH, LIBRARY_SETTINGS, REQUESTS_SETTINGS } from '../components/navItems'
import { durationSeconds } from './durationModel'
import { AREAS, areaOf, JOBS_AREAS, LIBRARY_AREAS, OTHER_PAGE_AREAS, KEY_HELP, keyShownFor, OPTION_LABELS, PLAYBACK_AREAS, PROVIDED_KEYS, type SettingArea, draftOf, dotKeyOf, isAdvanced, parseDraft, settingLabel, SOURCE_LABEL, secretState, settingsKey } from './settingsModel'
import { SettingsGeneral } from './SettingsGeneral'
import { SignInStatus } from './SignInStatus'
import { HardwareAdvice } from './HardwareAdvice'
import { MetadataServerRow } from './MetadataServerRow'
import { HardwareReport } from './HardwareReport'
import { StillsUsage } from './StillsUsage'
import { advise, backendChoices, defaultBackend, hardwareOn, usableBackends } from './hardwareModel'
import './pages.css'
import './Settings.css'
import { PAGE_LEADS } from '../components/PageLead'

/** What moss's refusal means, chosen by `code` and never by the message (API.md). */
function refusal(error: unknown): string {
  if (error instanceof ApiError) {
    const reason = (error.details as { reason?: string } | undefined)?.reason
    if (error.code === 'invalid_value') return reason ?? 'kownip refused that value.'
    if (error.code === 'invalid_setting') return 'kownip does not allow changing this setting.'
  }
  return describeError(error, '').message
}

interface RowProps {
  setting: ServerSetting
  advanced: boolean
  /** The Advanced switch is on: show the setting's key. */
  showKey: boolean
  saving: boolean
  saved: boolean
  error?: string
  onSave: (key: string, value: SettingValue | null) => void
  onInvalid: (key: string, message: string | undefined) => void
  /** Replaces the choices moss lists, for an enum whose valid values depend on this machine. */
  options?: string[]
}

/** The hardware acceleration keys, shown in their own section of the Transcoding tab. */
const isHardware = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key).startsWith('KOWNIP_TRANSCODE_HWACCEL')
const isTracks = (s: Pick<ServerSetting, 'key'>) => /^KOWNIP_PLAYBACK_(AUDIO_|SUBTITLE_)/.test(settingsKey(s.key))
const isResume = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key).startsWith('KOWNIP_PLAYBACK_RESUME_')
const isProvider = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key) === 'KOWNIP_METADATA_PROVIDER'
const isApiKey = (s: Pick<ServerSetting, 'key'>) => /^KOWNIP_METADATA_T[MV]DB_API_KEY$/.test(settingsKey(s.key))
const isStills = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key).startsWith('KOWNIP_METADATA_STILLS')
const isSearch = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key).startsWith('KOWNIP_SEARCH_')
const isProxy = (s: Pick<ServerSetting, 'key'>) => settingsKey(s.key) === 'KOWNIP_SERVER_TRUSTED_PROXIES'
const isStartup = (s: Pick<ServerSetting, 'key'>) => /^(KOWNIP_ACCOUNTS_COOKIE_|KOWNIP_ACCOUNTS_SETUP_)/.test(settingsKey(s.key))

/** One area of the page and the rows it shows. */
type Section = (typeof AREAS)[number] & { rows: ServerSetting[] }

/** Settings that hold a list. moss stores it on one line, comma-separated; the field shows one entry on each line. */
const LIST_KEYS = new Set(['KOWNIP_SERVER_TRUSTED_PROXIES'])
const listLines = (text: string) => text.split(/[\s,]+/).filter(Boolean)

const PROXY_ABOUT = 'If a reverse proxy (for example Traefik, nginx, Caddy or Cloudflare Tunnel) is in front of kownip, add its address here. kownip then reads the visitor\'s real address from the X-Forwarded-For header that the proxy sends. If you do not add the proxy, every request seems to come from the proxy. Then sign-in limits apply to all visitors as one, and logs show the proxy, not the visitor. Do not add an address that you do not control: kownip trusts the header only from the addresses in this list.'

/** The last address that sent a forwarding header but is not a trusted proxy, under the Proxy heading. */
function ProxyNotice({ address }: { address: string }) {
  return (
    <div className="set-notice" data-material="panel" aria-label="Proxy notice">
      <div className="set-notice-body" role="status">
        <span>Requests with a forwarding header came from <code>{address}</code>, which is not a trusted proxy. If this is your proxy, add it.</span>
      </div>
    </div>
  )
}

/** Schedule settings where `manual` (never on its own) is an answer. */
const MANUAL_SCHEDULES = new Set(['KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE'])

/** A list setting, one entry on each line. It saves when the field loses focus; Escape puts the saved list back. */
function ListInput({ value, labelId, hintId, invalid, disabled, onCommit, onCancel }: {
  value: string
  labelId: string
  hintId: string
  invalid: boolean
  disabled: boolean
  onCommit: (value: string) => void
  onCancel: () => void
}) {
  const shown = listLines(value).join('\n')
  const [text, setText] = useState(shown)
  const editing = useRef(false)
  useEffect(() => {
    if (!editing.current) setText(shown)
  }, [shown])
  const restore = () => { editing.current = false; setText(shown); onCancel() }
  return (
    <textarea
      className="kow-input set-list"
      aria-labelledby={labelId}
      aria-describedby={hintId}
      aria-invalid={invalid ? true : undefined}
      spellCheck={false}
      autoCapitalize="none"
      autoComplete="off"
      rows={Math.max(3, text.split('\n').length + 1)}
      value={text}
      disabled={disabled}
      onChange={(e) => { editing.current = true; setText(e.target.value) }}
      onBlur={() => {
        const next = listLines(text).join(', ')
        if (next === listLines(value).join(', ')) { restore(); return }
        editing.current = false
        onCommit(next)
      }}
      onKeyDown={(e) => { if (e.key === 'Escape') restore() }}
    />
  )
}

function SettingRow({ setting, advanced, showKey, saving, saved, error, onSave, onInvalid, options }: RowProps) {
  const labelId = useId()
  const hintId = useId()
  const [draft, setDraft] = useState(draftOf(setting))
  const typing = useRef(false)
  const key = settingsKey(setting.key)
  const label = settingLabel(key)

  // A fresh value from moss replaces the draft, unless the person is in the middle of typing.
  useEffect(() => {
    if (!typing.current) setDraft(draftOf(setting))
  }, [setting])

  const commit = () => {
    typing.current = false
    if (draft.trim() === draftOf(setting)) { onInvalid(setting.key, undefined); return }
    const parsed = parseDraft(setting, draft)
    if (!parsed.ok) { onInvalid(setting.key, parsed.message); return }
    onSave(setting.key, parsed.value)
  }

  const reset = () => {
    typing.current = false
    onSave(setting.key, null)
  }

  const [entering, setEntering] = useState(false)
  // A key moss may ship its own of: "Use provided" or "Bring your own". Choosing "Bring your own" opens the field before
  // anything is stored, so the choice is held here until a key is saved or the person goes back.
  const provided = setting.type === 'secret' && setting.writable && PROVIDED_KEYS.has(key)
  const [picking, setPicking] = useState(false)
  const own = provided && (setting.source === 'stored' || picking)
  const state = secretState(setting)
  const noun = key.endsWith('_TOKEN') ? 'token' : 'key'
  const [secret, setSecret] = useState('')
  const secretField = useRef<HTMLInputElement>(null)
  // Opening the field puts the cursor in it, once.
  useEffect(() => { if (entering) secretField.current?.focus() }, [entering])
  const sendSecret = () => {
    const value = secret.trim()
    if (!value) { onInvalid(setting.key, `Paste the ${noun} first.`); return }
    onSave(setting.key, value)
    setSecret('')
    setEntering(false)
    setPicking(false)
  }
  const cancelSecret = () => { setSecret(''); setEntering(false); setPicking(false); onInvalid(setting.key, undefined) }
  const chooseSource = (next: string) => {
    if (next === 'own') { setPicking(true); setEntering(setting.source !== 'stored'); return }
    cancelSecret()
    if (setting.source === 'stored') onSave(setting.key, null)
  }
  const help = KEY_HELP[key]

  const secretForm = (
    <form className="set-secret" onSubmit={(e) => { e.preventDefault(); sendSecret() }}>
      <TextInput
        type="password"
        aria-labelledby={labelId}
        aria-describedby={hintId}
        autoComplete="off"
        spellCheck={false}
        ref={secretField}
        placeholder={`Paste your ${noun}`}
        value={secret}
        disabled={saving}
        onChange={(e) => setSecret(e.target.value)}
        onKeyDown={(e) => { if (e.key === 'Escape') cancelSecret() }}
      />
      <button type="submit" className="btn primary" disabled={saving}>Save</button>
      <button type="button" className="btn" onClick={cancelSecret}>Cancel</button>
    </form>
  )

  let control
  if (provided) {
    control = (
      <Segmented
        label={`${label} source`}
        options={['provided', 'own']}
        labels={{ provided: 'Use provided', own: 'Bring your own' }}
        value={own ? 'own' : 'provided'}
        disabled={saving}
        onChange={chooseSource}
      />
    )
  } else if (setting.type === 'secret' && setting.writable) {
    // The key is never shown again once saved: the row says whether one is set and lets you replace or remove it.
    control = entering ? secretForm : (
      <>
        <span className={`pill ${state.tone}`} title={state.title}>{state.label}</span>
        <button type="button" className="btn" disabled={saving} onClick={() => setEntering(true)}>{setting.set ? 'Replace' : `Add ${noun}`}</button>
      </>
    )
  } else if (setting.type === 'secret') {
    control = <span className={`pill ${state.tone}`} title={state.title}>{state.label}</span>
  } else if (!setting.writable) {
    control = <span className="set-readonly">{draftOf(setting) || 'Not set'}</span>
  } else if (LIST_KEYS.has(key)) {
    control = (
      <ListInput
        value={draftOf(setting)}
        labelId={labelId}
        hintId={hintId}
        invalid={!!error}
        disabled={saving}
        onCommit={(value) => onSave(setting.key, value)}
        onCancel={() => onInvalid(setting.key, undefined)}
      />
    )
  } else if (setting.type === 'enum' && (options ?? setting.options)?.length === 1) {
    // One choice is no choice: show it, fixed.
    control = <span className="set-readonly">{(options ?? setting.options)![0]}</span>
  } else if (setting.type === 'enum' && (options ?? setting.options)) {
    control = (
      <Segmented
        label={label}
        options={(options ?? setting.options)!}
        labels={OPTION_LABELS[key]}
        value={draftOf(setting)}
        disabled={saving}
        onChange={(value) => onSave(setting.key, value)}
      />
    )
  } else if (setting.type === 'schedule') {
    // moss checks the text; only a schedule it accepts, and that differs from the stored one, is saved.
    control = (
      <ScheduleInput
        value={draftOf(setting)}
        label={label}
        allowManual={MANUAL_SCHEDULES.has(key)}
        disabled={saving}
        onChange={(text, valid) => { if (valid && text !== draftOf(setting)) onSave(setting.key, text) }}
      />
    )
  } else if (setting.type === 'duration' && durationSeconds(draftOf(setting)) !== undefined) {
    control = (
      <DurationInput
        value={draftOf(setting)}
        label={label}
        labelledBy={labelId}
        describedBy={hintId}
        invalid={!!error}
        disabled={saving}
        onCommit={(text) => {
          const parsed = parseDraft(setting, text)
          if (!parsed.ok) onInvalid(setting.key, parsed.message)
          else onSave(setting.key, parsed.value)
        }}
        onInvalid={(message) => onInvalid(setting.key, message)}
      />
    )
  } else {
    control = (
      <TextInput
        aria-labelledby={labelId}
        aria-describedby={hintId}
        aria-invalid={error ? true : undefined}
        inputMode={setting.type === 'integer' ? 'numeric' : undefined}
        spellCheck={false}
        autoComplete="off"
        value={draft}
        disabled={saving}
        onChange={(e) => { typing.current = true; setDraft(e.target.value) }}
        onBlur={commit}
        onKeyDown={(e) => {
          if (isCommitEnter(e)) e.currentTarget.blur()
          if (e.key === 'Escape') { typing.current = false; setDraft(draftOf(setting)); onInvalid(setting.key, undefined) }
        }}
      />
    )
  }

  const hasDefault = setting.default !== undefined && setting.default !== ''
  // A choice with one option has nothing to reset to.
  const fixed = setting.type === 'enum' && (options ?? setting.options)?.length === 1
  return (
    <SettingsRow
      id={setting.key}
      name={label}
      nameId={labelId}
      tag={advanced ? 'Advanced' : undefined}
      tone={advanced ? 'advanced' : undefined}
      badge={provided && <span className={`pill ${state.tone}`} title={state.title}>{state.label}</span>}
      desc={setting.description}
      details={help && (
        <span className="kow-set-desc">
          Have your own {help.name} key? Add it here. <a href={help.href} target="_blank" rel="noreferrer">Get a {help.name} key</a>
        </span>
      )}
      meta={(
        <>
          {showKey && <code>{dotKeyOf(setting.key)}</code>}
          {SOURCE_LABEL[setting.source] && <span className="set-source" data-source={setting.source}>{SOURCE_LABEL[setting.source]}</span>}
          {setting.writable && hasDefault && setting.source !== 'default' && <span>Default {String(setting.default)}</span>}
          {setting.restart_required && <span>Restart needed</span>}
        </>
      )}
      metaId={hintId}
      error={error}
      saved={saved}
      extra={own && (
        <div className="set-extra">
          {entering ? secretForm : (
            <button type="button" className="btn" disabled={saving} onClick={() => setEntering(true)}>Replace key</button>
          )}
        </div>
      )}
    >
      {control}
      {setting.writable && (setting.source === 'file' || setting.source === 'stored') && !fixed && !provided && (
        <button type="button" className="set-reset" aria-label={`Reset ${label}`} title="Reset to default" disabled={saving} onClick={reset}>
          <ResetIcon />
        </button>
      )}
    </SettingsRow>
  )
}

const SETTINGS_AREAS = AREAS.map((a) => a.id).filter((id) => !PLAYBACK_AREAS.includes(id) && !LIBRARY_AREAS.includes(id) && !JOBS_AREAS.includes(id) && !OTHER_PAGE_AREAS.includes(id))

/** The page of each area that is not on Settings, Playback, Library or Jobs (`OTHER_PAGE_AREAS`). */
const OTHER_PAGE: Partial<Record<SettingArea, string>> = { requests: REQUESTS_SETTINGS, strm: `${APPS_PATH}/strm`, webdav: `${APPS_PATH}/webdav`, mount: `${APPS_PATH}/mount` }

function areaPath(area: SettingArea, params: URLSearchParams) {
  const next = new URLSearchParams(params)
  next.delete('area')
  const other = OTHER_PAGE[area]
  if (other) return other
  if (LIBRARY_AREAS.includes(area)) {
    return `${LIBRARY_SETTINGS}/${area}${next.size ? `?${next}` : ''}`
  }
  if (JOBS_AREAS.includes(area)) {
    return `${JOBS_SETTINGS}${next.size ? `?${next}` : ''}`
  }
  next.set('area', area)
  return `${PLAYBACK_AREAS.includes(area) ? '/playback' : '/settings'}?${next}`
}

export function Settings({ scope = 'server' }: { scope?: 'server' | 'library' }) {
  const [params] = useSearchParams()
  if (scope === 'library') return <SettingsPage title="Library" areas={LIBRARY_AREAS} library titleAction={<LibrarySettingsToggle open />} />
  const area = params.get('area')?.toLowerCase()
  if (area === 'libraries' || area === 'defaults') return <Navigate to={areaPath('defaults', params)} replace />
  if (area === 'metadata' || area === 'playback' || area === 'transcoding' || area === 'tasks') {
    return <Navigate to={areaPath(area, params)} replace />
  }
  return <SettingsPage title="Settings" areas={SETTINGS_AREAS} />
}

/** The environment variable of a server setting's registry name: `admin.settings.playback.link_ttl` is
    `KOWNIP_PLAYBACK_LINK_TTL`. */
export function envKeyOf(name: string): string {
  return `KOWNIP_${name.replace(/^admin\.settings\./, '').replace(/\./g, '_').toUpperCase()}`
}

export function PlaybackSettings() {
  return <SettingsPage title="Playback" areas={PLAYBACK_AREAS} />
}

export function JobsSettings() {
  return (
    <SettingsPage
      title="Jobs"
      areas={JOBS_AREAS}
      titleAction={<SettingsToggle open page={JOBS_PATH} settings={JOBS_SETTINGS} title="Jobs settings" />}
    />
  )
}

function SettingsPage({ title, areas, library = false, titleAction }: {
  title: string
  areas: readonly SettingArea[]
  library?: boolean
  titleAction?: ReactNode
}) {
  const hasTabs = areas.length > 1
  const keepEmpty = library || !hasTabs
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [savedKey, setSavedKey] = useState<string>()
  const [savingKey, setSavingKey] = useState<string>()
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const routeArea = useParams().area
  const wanted = hasTabs ? (library ? routeArea : params.get('area')) : areas[0]
  const chooseArea = (id: string) => {
    if (library) navigate(`${LIBRARY_SETTINGS}/${id}`, { replace: true })
    else setParams({ area: id }, { replace: true })
  }

  // The "Saved" stamp stays for a moment. Saving another key replaces it and restarts the wait.
  useEffect(() => {
    if (!savedKey) return
    const gone = window.setTimeout(() => setSavedKey(undefined), 2200)
    return () => window.clearTimeout(gone)
  }, [savedKey])

  const items = settingsQ.data?.items
  const [advanced, setAdvanced] = useStored(SETTINGS_ADVANCED)
  const sections = useMemo(
    () => AREAS.filter((a) => areas.includes(a.id)).map((area) => ({
      ...area,
      rows: (items ?? []).filter((s) => settingsKey(s.key) !== 'KOWNIP_SERVER_LOG_LEVEL' && areaOf(s) === area.id && (advanced || !isAdvanced(s))),
    })).filter((area) => keepEmpty || area.id === 'general' || area.rows.length > 0),
    [items, advanced, areas, keepEmpty],
  )
  // A link from search names a setting (`?setting=admin.settings.playback.link_ttl`). Its tab opens, Advanced
  // goes on when the setting is one, a setting of the other page moves there, and the row is tinted for a moment.
  const targetName = params.get('setting')
  const target = targetName ? items?.find((s) => settingsKey(s.key) === envKeyOf(targetName)) : undefined
  useEffect(() => {
    if (!target) return
    const area = areaOf(target)
    if (!areas.includes(area)) {
      navigate(areaPath(area, params), { replace: true })
      return
    }
    if (isAdvanced(target) && !advanced) setAdvanced(true)
    if (wanted !== area) navigate(areaPath(area, params), { replace: true })
  }, [target, areas, advanced, params, setAdvanced, navigate, wanted])
  const openIndex = Math.max(0, sections.findIndex((g) => g.id === wanted))
  const open = sections[openIndex]
  // Only the Transcoding tab shows the probe report, so only it asks moss for it.
  // After a hardware change the report is asked for again for a minute: a new device is probed in the background.
  const [watching, setWatching] = useState(false)
  useEffect(() => {
    if (!watching) return
    const stop = window.setTimeout(() => setWatching(false), 60_000)
    return () => window.clearTimeout(stop)
  }, [watching])
  const hardwareQ = useTranscodeHardware(open?.id === 'transcoding', watching)
  // A suggestion about the saved choice. It appears the first time the pointer enters the hardware section, once for
  // each visit to the tab, and stays until it is closed or says something new.
  const hwSetting = items?.find((s) => settingsKey(s.key) === 'KOWNIP_TRANSCODE_HWACCEL')
  const hwKey = hwSetting?.key ?? 'KOWNIP_TRANSCODE_HWACCEL'
  const advice = advise(hardwareQ.data?.backends, String(hwSetting?.value ?? 'none'))
  const [visit, setVisit] = useState({ tab: open?.id, seen: false })
  if (visit.tab !== open?.id) setVisit({ tab: open?.id, seen: false })
  const [dismissed, setDismissed] = useState<string>()
  const enterHardware = () => setVisit((v) => (v.seen ? v : { ...v, seen: true }))
  // A touch screen has no hover, so there the notice appears when the section is scrolled into view.
  const [hardwareEl, setHardwareEl] = useState<HTMLElement | null>(null)
  useEffect(() => {
    if (!hardwareEl || typeof IntersectionObserver === 'undefined' || !window.matchMedia?.('(hover: none)').matches) return
    const watch = new IntersectionObserver((entries) => { if (entries.some((e) => e.isIntersecting)) enterHardware() }, { rootMargin: '0px 0px -40% 0px' })
    watch.observe(hardwareEl)
    return () => watch.disconnect()
  }, [hardwareEl])
  const notice = advice && visit.seen && dismissed !== advice.text ? <HardwareAdvice advice={advice} onClose={() => setDismissed(advice.text)} /> : null
  // Switching Advanced off hides the tab you were on and shows the first one. The address follows, or
  // switching it on again would jump back to the tab that was hidden. Not before the settings have loaded:
  // until then only General exists, and a link to another tab must survive.
  useEffect(() => {
    if (items && wanted && open && open.id !== wanted && !target) navigate(areaPath(open.id, params), { replace: true })
  }, [items, wanted, open, navigate, params, target])
  const visibleItems = hasTabs
    ? (items ?? []).filter((s) => settingsKey(s.key) !== 'KOWNIP_SERVER_LOG_LEVEL')
    : (open?.rows ?? [])
  const changeable = visibleItems.filter((s) => s.writable).length

  const setError = (key: string, message: string | undefined) =>
    setErrors((prev) => {
      const next = { ...prev }
      if (message) next[key] = message
      else delete next[key]
      return next
    })

  const save = (key: string, value: SettingValue | null) => {
    setSavingKey(key)
    setError(key, undefined)
    patch.mutate({ [key]: value }, {
      onSuccess: () => {
        if (isHardware({ key })) setWatching(true)
        setSavedKey(key)
      },
      onError: (error) => setError(key, refusal(error)),
      onSettled: () => setSavingKey(undefined),
    })
  }

  const switchHardware = (next: boolean, start: string | undefined) => save(hwKey, next ? (start ?? 'none') : 'none')

  const settingRows = (rows: ServerSetting[], options?: (setting: ServerSetting) => string[] | undefined) => rows.map((setting) => (
    <SettingRow
      key={setting.key}
      setting={setting}
      advanced={isAdvanced(setting)}
      showKey={advanced}
      saving={savingKey === setting.key}
      saved={savedKey === setting.key}
      error={errors[setting.key]}
      onSave={save}
      onInvalid={setError}
      options={options?.(setting)}
    />
  ))

  const rowsPanel = (rows: ServerSetting[]) => <SettingsGroup>{settingRows(rows)}</SettingsGroup>

  const hardwareBlock = (rows: ServerSetting[]) => {
    const mode = String(hwSetting?.value ?? 'none')
    const on = hardwareOn(mode)
    const backends = hardwareQ.data?.backends
    const start = defaultBackend(backends)
    const nothingUsable = usableBackends(backends).length === 0
    return (
      <div className="set-stack">
        <SettingsGroup>
          <SettingsRow
            name="Hardware Acceleration"
            desc={on || start || !hardwareQ.data?.backends.length
              ? 'Encode on the GPU instead of the CPU. Turning it on uses the fastest backend the probe found; you can change it below.'
              : 'No usable hardware was found on this machine, so streams are encoded in software.'}
          >
            <Switch
              label={on ? 'On' : 'Off'}
              checked={on}
              disabled={savingKey === hwKey || (!on && (hardwareQ.isPending || nothingUsable))}
              onChange={(next) => switchHardware(next, start)}
            />
          </SettingsRow>
        </SettingsGroup>
        <HardwareReport watching={watching} />
        <div className="set-expand" data-open={on} inert={!on}>
          <div className="set-expand-inner">
            <SettingsGroup>
              {settingRows(rows, (setting) => (setting.key === hwKey ? backendChoices(backends, mode) : undefined))}
            </SettingsGroup>
          </div>
        </div>
      </div>
    )
  }

  const untrustedProxy = settingsQ.data?.untrusted_proxy
  // Only the keys of the chosen metadata server are offered; Hybrid offers both.
  const provider = String(items?.find(isProvider)?.value ?? 'tmdb')

  // One area's body. It is drawn for the area SettingsArea gives, which is the old one while it fades out.
  const areaBody = (open: Section | undefined) => {
    if (!open) return null
    const keyRows = open.id === 'metadata' ? open.rows.filter((r) => isApiKey(r) && keyShownFor(settingsKey(r.key), provider)) : []
    // With no other transcoding rows, the area's own intro sits beside the hardware panel.
    const hardwareOnly = open.id === 'transcoding' && !open.rows.some((r) => !isHardware(r))
    // The Spotlight points at the row once its area is drawn.
    const lit = open.rows.find((row) => row === target)
    return (
      <>
        {lit && <SettingSpot setting={lit} />}
        {open.id === 'naming' && <NamingPanel />}
        {keepEmpty && open.id !== 'naming' && open.rows.length === 0 && (
          <SettingsSection title={open.title} about={open.about}>
            <SettingsEmpty>{advanced ? 'No settings here.' : 'Turn on Advanced to see more settings.'}</SettingsEmpty>
          </SettingsSection>
        )}
        {open.id !== 'naming' && !(keepEmpty && open.rows.length === 0) && (open.id !== 'metadata' && open.id !== 'playback' || open.rows.some((r) =>
          open.id === 'metadata' ? isProvider(r) : !isTracks(r) && !isResume(r)
        )) && (
          <SettingsSection
            title={open.title}
            about={open.about}
            note={hardwareOnly && notice}
            ref={hardwareOnly ? setHardwareEl : undefined}
            onMouseEnter={hardwareOnly ? enterHardware : undefined}
          >
            {open.id === 'general' ? (
              <SettingsGeneral />
            ) : open.id === 'signin' ? (
              <div className="set-stack">
                <SignInStatus />
                {rowsPanel(open.rows)}
              </div>
            ) : open.id === 'transcoding' ? (
              hardwareOnly
                ? open.rows.some(isHardware) && hardwareBlock(open.rows.filter(isHardware))
                : rowsPanel(open.rows.filter((r) => !isHardware(r)))
            ) : open.id === 'metadata' ? (
              <SettingsGroup>
                {open.rows.filter(isProvider).map((setting) => (
                  <MetadataServerRow
                    key={setting.key}
                    setting={setting}
                    saving={savingKey === setting.key}
                    saved={savedKey === setting.key}
                    error={errors[setting.key]}
                    onSave={save}
                  />
                ))}
              </SettingsGroup>
            ) : rowsPanel(open.rows.filter((r) =>
              !(open.id === 'playback' && (isTracks(r) || isResume(r)))
            ))}
          </SettingsSection>
        )}
        {open.id === 'playback' && open.rows.some(isTracks) && (
          <SettingsSection title="Audio and subtitles" about="Choose server defaults for audio and subtitle track selection.">
            {rowsPanel(open.rows.filter(isTracks))}
          </SettingsSection>
        )}
        {open.id === 'playback' && open.rows.some(isResume) && (
          <SettingsSection title="Resume and watched" about="Choose when playback can be resumed and when a title is marked watched.">
            {rowsPanel(open.rows.filter(isResume))}
          </SettingsSection>
        )}
        {keyRows.length > 0 && (
          <SettingsSection title="API keys" about="Only the keys the chosen metadata server uses are listed. kownip may come with a shared TMDB key; bring your own to avoid sharing its rate limit. TVDB needs a key of your own. A key is stored on the server and is never shown again.">
            {rowsPanel(keyRows)}
          </SettingsSection>
        )}
        {open.id === 'metadata' && open.rows.some((r) => !isProvider(r) && !isApiKey(r) && !isSearch(r) && !isStills(r)) && (
          <SettingsSection title="Language and region" about="The language and country titles are looked up in, and how kownip talks to the metadata servers.">
            {rowsPanel(open.rows.filter((r) => !isProvider(r) && !isApiKey(r) && !isSearch(r) && !isStills(r)))}
          </SettingsSection>
        )}
        {open.id === 'metadata' && open.rows.some(isStills) && (
          <SettingsSection title="Episode stills" about="Full-size episode stills are shown in episode details; the small ones are always kept. A full-size still that is over a limit is deleted and downloaded again when someone opens it.">
            <div className="set-stack">
              <StillsUsage />
              {rowsPanel(open.rows.filter(isStills))}
            </div>
          </SettingsSection>
        )}
        {open.id === 'metadata' && open.rows.some(isSearch) && (
          <SettingsSection title="Search" about="Control online searches, metadata retention, and which translated titles are searchable.">
            {rowsPanel(open.rows.filter(isSearch))}
          </SettingsSection>
        )}
        {open.id === 'general' && open.rows.some((r) => !isStartup(r) && !isProxy(r)) && (
          <SettingsSection title="Server" about="The server's name, address, where kownip keeps its data, and who may read its metrics.">
            {rowsPanel(open.rows.filter((r) => !isStartup(r) && !isProxy(r)))}
          </SettingsSection>
        )}
        {open.id === 'general' && open.rows.some(isProxy) && (
          <SettingsSection
            title="Proxy"
            about={PROXY_ABOUT}
            note={untrustedProxy && <ProxyNotice address={untrustedProxy} />}
          >
            {rowsPanel(open.rows.filter(isProxy))}
          </SettingsSection>
        )}
        {open.id === 'general' && open.rows.some(isStartup) && (
          <SettingsSection title="Sign-in and setup" about="Startup settings for the first-run setup and secure sign-in cookies.">
            {rowsPanel(open.rows.filter(isStartup))}
          </SettingsSection>
        )}
        {open.id === 'transcoding' && open.rows.some(isHardware) && !hardwareOnly && (
          <SettingsSection
            title="Hardware Acceleration"
            about="Encode on the GPU instead of the CPU. kownip probes this machine when it starts and fills in what works. A change applies to streams that start afterwards; ones already playing keep their encoder."
            note={notice}
            ref={setHardwareEl}
            onMouseEnter={enterHardware}
          >
            {hardwareBlock(open.rows.filter(isHardware))}
          </SettingsSection>
        )}
      </>
    )
  }

  const loading = settingsQ.isPending
  const failed = settingsQ.isError && !settingsQ.data
  const lead = PAGE_LEADS.settings

  return (
    <div className="list-page page-head settings-page">
      <PageHeader
        title={title}
        lead={loading || failed ? lead.description : `${changeable} of ${visibleItems.length} settings can be changed here. ${lead.description}`}
        summary={lead.summary}
        actions={titleAction}
        phoneActions={titleAction && <SectionGear page={library ? LIBRARY_PATH : JOBS_PATH} />}
      >
        {!loading && !failed && <Switch label="Advanced" checked={advanced} onChange={setAdvanced} />}
      </PageHeader>

      {loading ? (
        <Panel aria-label="Loading settings" className="set-loading">
          <div className="set-skeleton" />
          <div className="set-skeleton" />
          <div className="set-skeleton" />
        </Panel>
      ) : failed ? (
        <section aria-label="Settings">
          <ErrorPanel error={settingsQ.error} title="Couldn't load the settings" onRetry={() => void settingsQ.refetch()} />
        </section>
      ) : (
        <>
          {open && hasTabs && (
            <SettingsTabs label={`${title} areas`} tabs={sections.map((g) => ({ id: g.id, label: g.title }))} tab={open.id} onChange={chooseArea}>
              {(panel) => <SettingsArea area={panel} tab={panel}>{(id) => areaBody(sections.find((g) => g.id === id))}</SettingsArea>}
            </SettingsTabs>
          )}
          {open && !hasTabs && <SettingsArea area={open.id}>{(id) => areaBody(sections.find((g) => g.id === id))}</SettingsArea>}
        </>
      )}
    </div>
  )
}

/** The Spotlight on the setting a link from search names. It is drawn with its row, so the row is there to scroll to. */
function SettingSpot({ setting }: { setting: ServerSetting }) {
  const spot = useSettingSpotlight(setting.key)
  const label = settingLabel(setting.key)
  return <Spotlight target={spot.find} label={`Setting: ${label}`} title={label} mark onClose={spot.close}>{setting.description}</Spotlight>
}

