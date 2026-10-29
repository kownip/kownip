import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { ApiError, type ServerSetting, type SettingValue } from '../api/client'
import { usePatchSettings, useSettings } from '../api/hooks'
import { useSearchParams } from 'react-router'
import { Segmented, Switch, TextInput } from '../components/Fields'
import { Panel } from '../components/Panel'
import { Tabs, tabPanelId } from '../components/Tabs'
import { Surface } from '../components/Surface'
import { ErrorIcon } from '../icons'
import { AREAS, areaOf, draftOf, isAdvanced, parseDraft, settingLabel, SOURCE_LABEL } from './settingsModel'
import { SettingsGeneral } from './SettingsGeneral'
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
}

function SettingRow({ setting, advanced, saving, saved, error, onSave, onInvalid }: RowProps) {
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

  let control
  if (setting.type === 'secret') {
    control = (
      <span className={`pill ${setting.set ? 'positive' : 'neutral'}`}>{setting.set ? 'Configured' : 'Not set'}</span>
    )
  } else if (!setting.writable) {
    control = <span className="set-readonly">{draftOf(setting) || 'Not set'}</span>
  } else if (setting.type === 'enum' && setting.options) {
    control = (
      <Segmented
        label={label}
        options={setting.options}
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
  return (
    <li className="set-row" data-writable={setting.writable || undefined} data-advanced={advanced || undefined}>
      <div className="set-text">
        <span className="set-namerow">
          <span className="set-name" id={labelId}>{label}</span>
          {advanced && <span className="set-tag">Advanced</span>}
        </span>
        <span className="set-desc">{setting.description}</span>
        <span className="set-meta" id={hintId}>
          <code>{setting.key}</code>
          <span className="set-source" data-source={setting.source}>{SOURCE_LABEL[setting.source]}</span>
          {setting.writable && hasDefault && setting.source !== 'default' && <span>Default {String(setting.default)}</span>}
          {setting.restart_required && <span>Restart needed</span>}
        </span>
        {error && <span className="set-error" role="alert">{error}</span>}
      </div>
      <div className="set-control">
        {control}
        <span className="set-stamp" role="status">{saved ? 'Saved' : ''}</span>
        {setting.writable && setting.source === 'stored' && (
          <button type="button" className="btn text" disabled={saving} onClick={reset}>Reset</button>
        )}
      </div>
    </li>
  )
}

export function Settings() {
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [savedKey, setSavedKey] = useState<string>()
  const [savingKey, setSavingKey] = useState<string>()
  const [loopback, setLoopback] = useState(false)
  const [params, setParams] = useSearchParams()
  const stamp = useRef<number>(undefined)

  useEffect(() => () => window.clearTimeout(stamp.current), [])

  const items = settingsQ.data?.items
  const [advanced, setAdvanced] = useAdvanced()
  const sections = useMemo(
    () => AREAS.map((area) => ({
      ...area,
      rows: area.id === 'general' ? [] : (items ?? []).filter((s) => areaOf(s) === area.id && (advanced || !isAdvanced(s))),
    })).filter((area) => area.id === 'general' || area.rows.length > 0),
    [items, advanced],
  )
  const openIndex = Math.max(0, sections.findIndex((g) => g.id === params.get('area')))
  const open = sections.find((g) => g.id === params.get('area')) ?? sections[0]
  // Switching Advanced off hides the tab you were on and shows the first one. The address follows, or
  // switching it on again would jump back to the tab that was hidden. Not before the settings have loaded:
  // until then only General exists, and a link to another tab must survive.
  const wanted = params.get('area')
  useEffect(() => {
    if (items && wanted && open && open.id !== wanted) setParams({ area: open.id }, { replace: true })
  }, [items, wanted, open, setParams])
  // Which way the tab moved decides which side the panel slides in from. Nothing animates on first load.
  const [last, setLast] = useState({ index: openIndex, dir: undefined as 'fwd' | 'back' | undefined })
  if (last.index !== openIndex) setLast({ index: openIndex, dir: openIndex > last.index ? 'fwd' : 'back' })
  const dir = last.dir
  const changeable = (items ?? []).filter((s) => s.writable).length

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
        setSavedKey(key)
        window.clearTimeout(stamp.current)
        stamp.current = window.setTimeout(() => setSavedKey(undefined), 2200)
      },
      onError: (error) => {
        const result = refusal(error)
        if (result.loopback) setLoopback(true)
        else setError(key, result.text)
      },
      onSettled: () => setSavingKey(undefined),
    })
  }

  const loading = settingsQ.isPending
  const failed = settingsQ.isError && !settingsQ.data

  return (
    <div className="list-page page-head settings-page">
      <div className="title-row">
        <h1>Settings</h1>
      </div>
      <p className="set-lead">
        {loading || failed ? '' : `${changeable} of ${items?.length ?? 0} settings can be changed here. `}
        A change applies at once and never interrupts a job that is already running.
      </p>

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
              label="Settings areas"
              tabs={sections.map((g) => ({ id: g.id, label: g.title }))}
              value={open?.id ?? ''}
              onChange={(id) => setParams({ area: id }, { replace: true })}
            />
            <Switch label="Advanced" checked={advanced} onChange={setAdvanced} />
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
              <div className="set-intro">
                <h2>{open.title}</h2>
                <p>{open.about}</p>
              </div>
              {open.id === 'general' ? (
                <SettingsGeneral />
              ) : (
                <Surface variant="panel" className="set-panel">
                  <ul className="set-rows">
                    {open.rows.map((setting) => (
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
              )}
            </section>
          )}
        </>
      )}
    </div>
  )
}
