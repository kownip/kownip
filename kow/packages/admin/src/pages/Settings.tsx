import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react'
import {
  ApiError,
  Segmented,
  Spotlight,
  Switch,
  TextInput,
  Panel,
  Tabs,
  tabPanelId,
  Surface,
  ErrorIcon,
  ResetIcon,
} from '@kow/shared'
import { type ServerSetting, type SettingValue } from '../api/client'
import { usePatchSettings, useSettings, useTranscodeHardware } from '../api/hooks'
import { useSearchParams } from 'react-router'
import { Navigate, useNavigate } from '../router'
import { AREAS, areaOf, KEY_HELP, keyShownFor, OPTION_LABELS, PLAYBACK_AREAS, PROVIDED_KEYS, type SettingArea, draftOf, isAdvanced, parseDraft, settingLabel, SOURCE_LABEL, secretState } from './settingsModel'
import { SettingsGeneral } from './SettingsGeneral'
import { HardwareAdvice } from './HardwareAdvice'
import { MetadataServerRow } from './MetadataServerRow'
import { HardwareReport } from './HardwareReport'
import { advise, backendChoices, defaultBackend, hardwareOn, usableBackends } from './hardwareModel'
import './pages.css'
import './Settings.css'

const ADVANCED_KEY = 'kow.settings.advanced'
function useAdvanced(): [boolean, (on: boolean) => void] {
  const [on, setOn] = useState(() => { try { return localStorage.getItem(ADVANCED_KEY) === '1' } catch { return false } })
  const set = (next: boolean) => { setOn(next); try { localStorage.setItem(ADVANCED_KEY, next ? '1' : '0') } catch { /* blocked storage must not break the page */ } }
  return [on, set]
}

/** What moss's refusal means, chosen by `code` and never by the message (API.md). */
function refusal(error: unknown): { text: string; loopback: boolean } {
  if (error instanceof ApiError) {
    if (error.code === 'loopback_only') return { text: '', loopback: true }
    const reason = (error.details as { reason?: string } | undefined)?.reason
    if (error.code === 'invalid_value') return { text: reason ?? 'moss refused that value.', loopback: false }
    if (error.code === 'invalid_setting') return { text: 'moss does not allow changing this setting.', loopback: false }
    return { text: `moss refused the change (${error.code}).`, loopback: false }
  }
  return { text: "Couldn't reach moss. Is it running?", loopback: false }
}

interface RowProps {
  setting: ServerSetting
  advanced: boolean
  saving: boolean
  saved: boolean
  error?: string
  onSave: (key: string, value: SettingValue | null) => void
  onInvalid: (key: string, message: string | undefined) => void
  /** Replaces the choices moss lists, for an enum whose valid values depend on this machine. */
  options?: string[]
}

/** The hardware acceleration keys, shown in their own section of the Transcoding tab. */
const isHardware = (s: Pick<ServerSetting, 'key'>) => s.key.startsWith('KOWNIP_TRANSCODE_HWACCEL')
const isTracks = (s: Pick<ServerSetting, 'key'>) => /^KOWNIP_PLAYBACK_(AUDIO_|SUBTITLE_)/.test(s.key)
const isResume = (s: Pick<ServerSetting, 'key'>) => s.key.startsWith('KOWNIP_PLAYBACK_RESUME_')
const isProvider = (s: Pick<ServerSetting, 'key'>) => s.key === 'KOWNIP_METADATA_PROVIDER'
const isApiKey = (s: Pick<ServerSetting, 'key'>) => /^KOWNIP_METADATA_T[MV]DB_API_KEY$/.test(s.key)
const isSearch = (s: Pick<ServerSetting, 'key'>) => s.key.startsWith('KOWNIP_SEARCH_')
const isStartup = (s: Pick<ServerSetting, 'key'>) => /^(KOWNIP_ACCOUNTS_COOKIE_|KOWNIP_ACCOUNTS_SETUP_)/.test(s.key)

function SettingRow({ setting, advanced, saving, saved, error, onSave, onInvalid, options }: RowProps) {
  const labelId = useId()
  const hintId = useId()
  const [draft, setDraft] = useState(draftOf(setting))
  const typing = useRef(false)
  const label = settingLabel(setting.key)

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
  const provided = setting.type === 'secret' && setting.writable && PROVIDED_KEYS.has(setting.key)
  const [picking, setPicking] = useState(false)
  const own = provided && (setting.source === 'stored' || picking)
  const state = secretState(setting)
  const [secret, setSecret] = useState('')
  const secretField = useRef<HTMLInputElement>(null)
  // Opening the field puts the cursor in it, once.
  useEffect(() => { if (entering) secretField.current?.focus() }, [entering])
  const sendSecret = () => {
    const value = secret.trim()
    if (!value) { onInvalid(setting.key, 'Paste the key first.'); return }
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
  const help = KEY_HELP[setting.key]

  const secretForm = (
    <form className="set-secret" onSubmit={(e) => { e.preventDefault(); sendSecret() }}>
      <TextInput
        type="password"
        aria-labelledby={labelId}
        aria-describedby={hintId}
        autoComplete="off"
        spellCheck={false}
        ref={secretField}
        placeholder="Paste your key"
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
        <button type="button" className="btn" disabled={saving} onClick={() => setEntering(true)}>{setting.set ? 'Replace' : 'Add key'}</button>
      </>
    )
  } else if (setting.type === 'secret') {
    control = <span className={`pill ${state.tone}`} title={state.title}>{state.label}</span>
  } else if (!setting.writable) {
    control = <span className="set-readonly">{draftOf(setting) || 'Not set'}</span>
  } else if (setting.type === 'enum' && (options ?? setting.options)?.length === 1) {
    // One choice is no choice: show it, fixed.
    control = <span className="set-readonly">{(options ?? setting.options)![0]}</span>
  } else if (setting.type === 'enum' && (options ?? setting.options)) {
    control = (
      <Segmented
        label={label}
        options={(options ?? setting.options)!}
        labels={OPTION_LABELS[setting.key]}
        value={draftOf(setting)}
        disabled={saving}
        onChange={(value) => onSave(setting.key, value)}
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
          if (e.key === 'Enter') e.currentTarget.blur()
          if (e.key === 'Escape') { typing.current = false; setDraft(draftOf(setting)); onInvalid(setting.key, undefined) }
        }}
      />
    )
  }

  const hasDefault = setting.default !== undefined && setting.default !== ''
  // A choice with one option has nothing to reset to.
  const fixed = setting.type === 'enum' && (options ?? setting.options)?.length === 1
  return (
    <li className="set-row" data-key={setting.key} data-writable={setting.writable || undefined} data-advanced={advanced || undefined}>
      <div className="set-text">
        <span className="set-namerow">
          <span className="set-name" id={labelId}>{label}</span>
          {advanced && <span className="set-tag">Advanced</span>}
          {provided && <span className={`pill ${state.tone}`} title={state.title}>{state.label}</span>}
        </span>
        <span className="set-desc">{setting.description}</span>
        {help && (
          <span className="set-desc">
            Have your own {help.name} key? Add it here. <a href={help.href} target="_blank" rel="noreferrer">Get a {help.name} key</a>
          </span>
        )}
        <span className="set-meta" id={hintId}>
          <code>{setting.key}</code>
          {SOURCE_LABEL[setting.source] && <span className="set-source" data-source={setting.source}>{SOURCE_LABEL[setting.source]}</span>}
          {setting.writable && hasDefault && setting.source !== 'default' && <span>Default {String(setting.default)}</span>}
          {setting.restart_required && <span>Restart needed</span>}
        </span>
        {error && <span className="set-error" role="alert">{error}</span>}
      </div>
      <div className="set-control">
        {control}
        {setting.writable && (setting.source === 'file' || setting.source === 'stored') && !fixed && !provided && (
          <button type="button" className="set-reset" aria-label={`Reset ${label}`} title="Reset to default" disabled={saving} onClick={reset}>
            <ResetIcon />
          </button>
        )}
        <span className="set-stamp" role="status">{saved ? 'Saved' : ''}</span>
      </div>
      {own && (
        <div className="set-extra">
          {entering ? secretForm : (
            <button type="button" className="btn" disabled={saving} onClick={() => setEntering(true)}>Replace key</button>
          )}
        </div>
      )}
    </li>
  )
}

/** The server settings, without the areas that live on the Playback page. */
const SETTINGS_AREAS = AREAS.map((a) => a.id).filter((id) => !PLAYBACK_AREAS.includes(id))

export function Settings() {
  // An old link to the Playback or Transcoding tab goes to its new page.
  const [params] = useSearchParams()
  const area = params.get('area')
  if (area && PLAYBACK_AREAS.includes(area as SettingArea)) return <Navigate to={`/playback?area=${area}`} replace />
  return <SettingsPage title="Settings" areas={SETTINGS_AREAS} />
}

/** Playback and Transcoding: their own page in the side rail, with its own tab strip. */
/** The environment variable of a server setting's registry name: `admin.settings.playback.link_ttl` is
    `KOWNIP_PLAYBACK_LINK_TTL`. */
export function envKeyOf(name: string): string {
  return `KOWNIP_${name.replace(/^admin\.settings\./, '').replace(/\./g, '_').toUpperCase()}`
}

export function PlaybackSettings() {
  return <SettingsPage title="Playback" areas={PLAYBACK_AREAS} />
}

function SettingsPage({ title, areas }: { title: string; areas: readonly SettingArea[] }) {
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [savedKey, setSavedKey] = useState<string>()
  const [savingKey, setSavingKey] = useState<string>()
  const [loopback, setLoopback] = useState(false)
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()

  // The "Saved" stamp stays for a moment. Saving another key replaces it and restarts the wait.
  useEffect(() => {
    if (!savedKey) return
    const gone = window.setTimeout(() => setSavedKey(undefined), 2200)
    return () => window.clearTimeout(gone)
  }, [savedKey])

  const items = settingsQ.data?.items
  const [advanced, setAdvanced] = useAdvanced()
  const sections = useMemo(
    () => AREAS.filter((a) => areas.includes(a.id)).map((area) => ({
      ...area,
      rows: (items ?? []).filter((s) => s.key !== 'KOWNIP_SERVER_LOG_LEVEL' && areaOf(s) === area.id && (advanced || !isAdvanced(s))),
    })).filter((area) => area.id === 'general' || area.rows.length > 0),
    [items, advanced, areas],
  )
  // A link from search names a setting (`?setting=admin.settings.playback.link_ttl`). Its tab opens, Advanced
  // goes on when the setting is one, a setting of the other page moves there, and the row is tinted for a moment.
  const targetName = params.get('setting')
  const target = targetName ? items?.find((s) => s.key === envKeyOf(targetName)) : undefined
  useEffect(() => {
    if (!target) return
    const area = areaOf(target)
    if (!areas.includes(area)) {
      navigate(`${PLAYBACK_AREAS.includes(area) ? '/playback' : '/settings'}?${new URLSearchParams({ area, setting: targetName! })}`, { replace: true })
      return
    }
    if (isAdvanced(target) && !advanced) setAdvanced(true)
    if (params.get('area') !== area) setParams({ area, setting: targetName! }, { replace: true })
  }, [target, areas, advanced, params, setParams, setAdvanced, navigate, targetName])
  const openIndex = Math.max(0, sections.findIndex((g) => g.id === params.get('area')))
  const open = sections.find((g) => g.id === params.get('area')) ?? sections[0]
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
  const advice = advise(hardwareQ.data?.backends, String(items?.find((s) => s.key === 'KOWNIP_TRANSCODE_HWACCEL')?.value ?? 'none'))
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
  const wanted = params.get('area')
  useEffect(() => {
    if (items && wanted && open && open.id !== wanted && !target) setParams({ area: open.id }, { replace: true })
  }, [items, wanted, open, setParams, target])
  // The Spotlight points at the row once its tab is open; closing it drops `setting` from the address.
  const lit = target && open?.id === areaOf(target) ? target : undefined
  const findRow = useCallback(() => Array.from(document.querySelectorAll<HTMLElement>('.set-row[data-key]')).find((el) => el.dataset.key === lit?.key) ?? null, [lit?.key])
  useEffect(() => { findRow()?.scrollIntoView?.({ block: 'center' }) }, [findRow, items, advanced, open?.id])
  const closeSpot = useCallback(() => setParams((p) => { const next = new URLSearchParams(p); next.delete('setting'); return next }, { replace: true }), [setParams])
  // Which way the tab moved decides which side the panel slides in from. Nothing animates on first load.
  const [last, setLast] = useState({ index: openIndex, dir: undefined as 'fwd' | 'back' | undefined })
  if (last.index !== openIndex) setLast({ index: openIndex, dir: openIndex > last.index ? 'fwd' : 'back' })
  const dir = last.dir
  const visibleItems = (items ?? []).filter((s) => s.key !== 'KOWNIP_SERVER_LOG_LEVEL')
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
        setLoopback(false)
        if (isHardware({ key })) setWatching(true)
        setSavedKey(key)
      },
      onError: (error) => {
        const result = refusal(error)
        if (result.loopback) setLoopback(true)
        else setError(key, result.text)
      },
      onSettled: () => setSavingKey(undefined),
    })
  }

  const switchHardware = (next: boolean, start: string | undefined) => save('KOWNIP_TRANSCODE_HWACCEL', next ? (start ?? 'none') : 'none')

  const hardwareBlock = (rows: ServerSetting[]) => {
    const mode = String(items?.find((s) => s.key === 'KOWNIP_TRANSCODE_HWACCEL')?.value ?? 'none')
    const on = hardwareOn(mode)
    const backends = hardwareQ.data?.backends
    const start = defaultBackend(backends)
    const nothingUsable = usableBackends(backends).length === 0
    return (
      <div className="set-stack">
        <Surface variant="panel" className="set-panel">
          <ul className="set-rows">
            <li className="set-row">
              <div className="set-text">
                <span className="set-name">Hardware Acceleration</span>
                <span className="set-desc">
                  {on || start || !hardwareQ.data?.backends.length
                    ? 'Encode on the GPU instead of the CPU. Turning it on uses the fastest backend the probe found; you can change it below.'
                    : 'No usable hardware was found on this machine, so streams are encoded in software.'}
                </span>
              </div>
              <div className="set-control">
                <Switch
                  label={on ? 'On' : 'Off'}
                  checked={on}
                  disabled={savingKey === 'KOWNIP_TRANSCODE_HWACCEL' || (!on && (hardwareQ.isPending || nothingUsable))}
                  onChange={(next) => switchHardware(next, start)}
                />
              </div>
            </li>
          </ul>
        </Surface>
        <HardwareReport watching={watching} />
        <div className="set-expand" data-open={on} inert={!on}>
          <div className="set-expand-inner">
            <Surface variant="panel" className="set-panel">
              <ul className="set-rows">
                {rows.map((setting) => (
                  <SettingRow
                    key={setting.key}
                    setting={setting}
                    advanced={isAdvanced(setting)}
                    saving={savingKey === setting.key}
                    saved={savedKey === setting.key}
                    error={errors[setting.key]}
                    onSave={save}
                    onInvalid={setError}
                    options={setting.key === 'KOWNIP_TRANSCODE_HWACCEL' ? backendChoices(backends, mode) : undefined}
                  />
                ))}
              </ul>
            </Surface>
          </div>
        </div>
      </div>
    )
  }

  const rowsPanel = (rows: ServerSetting[]) => (
    <Surface variant="panel" className="set-panel">
      <ul className="set-rows">
        {rows.map((setting) => (
          <SettingRow
            key={setting.key}
            setting={setting}
            advanced={isAdvanced(setting)}
            saving={savingKey === setting.key}
            saved={savedKey === setting.key}
            error={errors[setting.key]}
            onSave={save}
            onInvalid={setError}
          />
        ))}
      </ul>
    </Surface>
  )

  // Only the keys of the chosen metadata server are offered; Hybrid offers both.
  const provider = String(items?.find(isProvider)?.value ?? 'tmdb')
  const keyRows = open?.id === 'metadata' ? open.rows.filter((r) => isApiKey(r) && keyShownFor(r.key, provider)) : []

  const loading = settingsQ.isPending
  const failed = settingsQ.isError && !settingsQ.data

  return (
    <div className="list-page page-head settings-page">
      {lit && <Spotlight target={findRow} label={`Setting: ${settingLabel(lit.key)}`} title={settingLabel(lit.key)} mark onClose={closeSpot}>{lit.description}</Spotlight>}
      <div className="title-row">
        <h1>{title}</h1>
      </div>
      <div className="set-leadrow">
        <p className="set-lead">
          {loading || failed ? '' : `${changeable} of ${visibleItems.length} settings can be changed here. `}
          A change applies at once and never interrupts a job that is already running.
        </p>
        {!loading && !failed && <Switch label="Advanced" checked={advanced} onChange={setAdvanced} />}
      </div>

      {loopback && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>moss only accepts changes from the machine it runs on until accounts exist. Open KOW there to change settings.</span>
        </div>
      )}

      {loading ? (
        <Panel aria-label="Loading settings" className="set-loading">
          <div className="set-skeleton" />
          <div className="set-skeleton" />
          <div className="set-skeleton" />
        </Panel>
      ) : failed ? (
        <Surface variant="panel" aria-label="Settings">
          <div className="err" role="alert">
            <ErrorIcon />
            <span>Couldn't load settings. Is moss running?</span>
            <button className="btn text" type="button" onClick={() => void settingsQ.refetch()}>Retry</button>
          </div>
        </Surface>
      ) : (
        <>
          <div className="set-tabbar">
            <Tabs
              label={`${title} areas`}
              tabs={sections.map((g) => ({ id: g.id, label: g.title }))}
              value={open?.id ?? ''}
              onChange={(id) => setParams({ area: id }, { replace: true })}
            />
          </div>
          {open && (
            <section
              key={open.id}
              data-dir={dir}
              className="set-section"
              role="tabpanel"
              id={tabPanelId(open.id)}
              aria-labelledby={`tab-${open.id}`}
            >
              {/* Each intro sits beside its own content in a block, so a sticky intro can only travel
                  within its block and two intros never overlap. */}
              {(open.id !== 'metadata' && open.id !== 'playback' || open.rows.some((r) =>
                open.id === 'metadata' ? isProvider(r) : !isTracks(r) && !isResume(r)
              )) && <div className="set-block" ref={open.id === 'transcoding' && !open.rows.some((r) => !isHardware(r)) ? setHardwareEl : undefined} onMouseEnter={open.id === 'transcoding' && !open.rows.some((r) => !isHardware(r)) ? enterHardware : undefined}>
                <div className="set-intro">
                  <h2>{open.title}</h2>
                  <p>{open.about}</p>
                  {open.id === 'transcoding' && !open.rows.some((r) => !isHardware(r)) && notice}
                </div>
                {open.id === 'general' ? (
                  <SettingsGeneral />
                ) : open.id === 'transcoding' ? (
                  <>
                    {open.rows.some((r) => !isHardware(r)) && rowsPanel(open.rows.filter((r) => !isHardware(r)))}
                    {/* With no other transcoding rows the area's own intro already sits beside the hardware panel. */}
                    {open.rows.some(isHardware) && !open.rows.some((r) => !isHardware(r)) && hardwareBlock(open.rows.filter(isHardware))}
                  </>
                ) : open.id === 'metadata' ? (
                  <div className="set-stack">
                    <Surface variant="panel" className="set-panel">
                      <ul className="set-rows">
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
                      </ul>
                    </Surface>
                  </div>
                ) : rowsPanel(open.rows.filter((r) =>
                  !(open.id === 'playback' && (isTracks(r) || isResume(r)))
                ))}
              </div>}
              {open.id === 'playback' && open.rows.some(isTracks) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Audio and subtitles</h2>
                    <p>Choose server defaults for audio and subtitle track selection.</p>
                  </div>
                  {rowsPanel(open.rows.filter(isTracks))}
                </div>
              )}
              {open.id === 'playback' && open.rows.some(isResume) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Resume and watched</h2>
                    <p>Choose when playback can be resumed and when a title is marked watched.</p>
                  </div>
                  {rowsPanel(open.rows.filter(isResume))}
                </div>
              )}
              {keyRows.length > 0 && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>API keys</h2>
                    <p>Only the keys the chosen metadata server uses are listed. moss may come with a shared TMDB key; bring your own to avoid sharing its rate limit. TVDB needs a key of your own. A key is stored on the server and is never shown again.</p>
                  </div>
                  {rowsPanel(keyRows)}
                </div>
              )}
              {open.id === 'metadata' && open.rows.some((r) => !isProvider(r) && !isApiKey(r) && !isSearch(r)) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Language and region</h2>
                    <p>The language and country titles are looked up in, and how moss talks to the metadata servers.</p>
                  </div>
                  {rowsPanel(open.rows.filter((r) => !isProvider(r) && !isApiKey(r) && !isSearch(r)))}
                </div>
              )}
              {open.id === 'metadata' && open.rows.some(isSearch) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Search</h2>
                    <p>Control online searches, metadata retention, and which translated titles are searchable.</p>
                  </div>
                  {rowsPanel(open.rows.filter(isSearch))}
                </div>
              )}
              {open.id === 'general' && open.rows.some((r) => !isStartup(r)) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Server</h2>
                    <p>The server's name, address, and where moss keeps its data.</p>
                  </div>
                  {rowsPanel(open.rows.filter((r) => !isStartup(r)))}
                </div>
              )}
              {open.id === 'general' && open.rows.some(isStartup) && (
                <div className="set-block">
                  <div className="set-intro">
                    <h2>Sign-in and setup</h2>
                    <p>Startup settings for the first-run setup and secure sign-in cookies.</p>
                  </div>
                  {rowsPanel(open.rows.filter(isStartup))}
                </div>
              )}
              {open.id === 'transcoding' && open.rows.some(isHardware) && open.rows.some((r) => !isHardware(r)) && (
                <div className="set-block" ref={setHardwareEl} onMouseEnter={enterHardware}>
                  <div className="set-intro">
                    <h2>Hardware Acceleration</h2>
                    <p>Encode on the GPU instead of the CPU. moss probes this machine when it starts and fills in what works. A change applies to streams that start afterwards; ones already playing keep their encoder.</p>
                    {notice}
                  </div>
                  {hardwareBlock(open.rows.filter(isHardware))}
                </div>
              )}
            </section>
          )}
        </>
      )}
    </div>
  )
}
