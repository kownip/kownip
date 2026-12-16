import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { BackIcon, WatchTogetherIcon, PlayIcon, SettingGroup, SettingRow, SettingStepperRow, SettingSwitchRow, SettingValueRow, SyncIcon, TextInput, isCommitEnter } from '@kow/shared'
import { isHostLike, findMe } from '../roster'
import type { Settings } from '../protocol'
import { useWatchTogether } from '../useWatchTogether'
import { setWatchTogetherPrefs, useWatchTogetherPrefs } from '../prefs'
import { useSheetHead } from './sheetHead'

/* ---- settings ---- */

export type SettingsSection = 'room' | 'playback' | 'device'

const CONTROL = [{ value: 'everyone', label: 'Everyone' }, { value: 'host', label: 'Host only' }] as const

const CONTROL_NOTE = { everyone: 'Everyone can play, pause and seek.', host: 'Only the host and the acting host can play, pause and seek.' }

const QUEUE_ADDS = [{ value: 'host', label: 'Only the host' }, { value: 'ask', label: 'Ask the host' }, { value: 'anyone', label: 'Anyone adds' }] as const

const QUEUE_NOTE = {
  host: 'Only the host adds titles to the queue.',
  ask: 'Members ask. The host accepts or declines.',
  anyone: 'Every member adds titles to the end of the queue.',
}

const STALL = [{ value: 'pause_once', label: 'Pause once' }, { value: 'never', label: 'Never pause' }, { value: 'always', label: 'Always pause' }] as const

const STALL_NOTE = {
  pause_once: 'The room waits for a member who stalls. After 3 stalls, that member catches up alone.',
  never: 'The room plays on. A member who stalls catches up alone.',
  always: 'The room waits each time a member stalls.',
}

const ACCESS = [{ value: 'open', label: 'Open' }, { value: 'closed', label: 'Closed' }, { value: 'hidden', label: 'Hidden' }] as const

const ACCESS_NOTE = { open: 'Anyone with access can join.', closed: 'People need the code or an invite.', hidden: 'Only invited people see the room.' }

/** The wait choices (seconds), inside the range moss takes (3 to 30 s). */
const WAITS = [3, 5, 10, 20, 30]

export const MEMBER_LIMIT = { min: 2, max: 16 }

/** A number that the person steps: shown at once, sent to the room when the steps stop. */
function useStepped(value: number, commit: (v: number) => void): [number, (v: number) => void] {
  const [own, setOwn] = useState<number>()
  const timer = useRef(0)
  useEffect(() => () => window.clearTimeout(timer.current), [])
  return [own ?? value, (v) => {
    setOwn(v)
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => { commit(v); setOwn(undefined) }, 300)
  }]
}

const PLACES = [{ value: 'player', label: 'Player' }, { value: 'menu', label: 'Watch Together menu' }] as const

/** This device's own sync setting: any member changes it, and it stays on this device. */
function DeviceSection() {
  const p = useWatchTogetherPrefs()
  return (
    <SettingGroup footer="Small gaps to the room close without a seek: the video plays up to 5% faster or slower. Off: a seek closes them.">
      <SettingSwitchRow label="Smooth Catch-Up" checked={p.nudge} onChange={(v) => setWatchTogetherPrefs({ nudge: v })} />
    </SettingGroup>
  )
}

const choiceLabel = <T extends string>(choices: readonly { value: T; label: string }[], value: T): string => choices.find((c) => c.value === value)?.label ?? value

/** "Open", "Closed" or "Hidden". */
export const accessLabel = (access: Settings['access']): string => choiceLabel(ACCESS, access)

/** Opt-in debug readouts for this device only. */
function DebugSection() {
  const p = useWatchTogetherPrefs()
  const anyOn = p.showRoomTime || p.showDelta || p.showSyncMeter
  return (
    <SettingGroup title="Debug" footer="The gap and meter show this device against the room: + ahead (rushing), − behind (dragging).">
      <SettingSwitchRow label="Show Room Time" checked={p.showRoomTime} onChange={(v) => setWatchTogetherPrefs({ showRoomTime: v })} />
      <SettingSwitchRow label="Show Time Gap" checked={p.showDelta} onChange={(v) => setWatchTogetherPrefs({ showDelta: v })} />
      <SettingSwitchRow label="Show Sync Meter" checked={p.showSyncMeter} onChange={(v) => setWatchTogetherPrefs({ showSyncMeter: v })} />
      <SettingValueRow label="Show Them In" value={p.timePlace} choices={PLACES} disabled={!anyOn} onChange={(v) => setWatchTogetherPrefs({ timePlace: v })} />
    </SettingGroup>
  )
}

/** One section of the room's settings as grouped lists. The room and playback sections are the host's: a member who
    cannot change them never gets them (`editableSettingsTabs`). */
export function SettingsFields({ section }: { section: SettingsSection }) {
  const watchTogether = useWatchTogether()!
  const s = watchTogether.room!.settings
  const [name, setName] = useState(s.name)
  const [seen, setSeen] = useState(s.name)
  if (s.name !== seen) { setSeen(s.name); setName(s.name) }
  const set = (settings: Partial<Settings>) => watchTogether.send({ t: 'set_settings', ...settings })
  const saveName = () => { const t = name.trim(); if (t && t !== s.name) set({ name: t }) }
  const [limit, stepLimit] = useStepped(s.max_members, (v) => set({ max_members: v }))
  const wait = Math.round(s.gate_timeout_ms / 1000)
  const waits = (WAITS.includes(wait) ? WAITS : [...WAITS, wait].sort((x, y) => x - y)).map((n) => ({ value: String(n), label: `${n} s` }))

  return (
    <div className="wt-settings">
      {section === 'room' && (
        <>
          <SettingGroup>
            <SettingRow label="Name">
              <TextInput className="wt-name-input" aria-label="Name" value={name} maxLength={40} onChange={(e) => setName(e.target.value)} onBlur={saveName} onKeyDown={(e) => { if (isCommitEnter(e)) saveName() }} />
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Joining" footer={ACCESS_NOTE[s.access]}>
            <SettingValueRow label="Who Can Join" value={s.access} choices={ACCESS} onChange={(v) => set({ access: v })} />
            <SettingStepperRow label="Member Limit" value={limit} min={MEMBER_LIMIT.min} max={MEMBER_LIMIT.max} onChange={stepLimit} />
          </SettingGroup>
        </>
      )}
      {section === 'playback' && (
        <>
          <SettingGroup footer={`${CONTROL_NOTE[s.control]} ${STALL_NOTE[s.stall_policy]} ${QUEUE_NOTE[s.queue_adds]}`}>
            <SettingValueRow label="Who Controls Playback" value={s.control} choices={CONTROL} onChange={(v) => set({ control: v })} />
            <SettingValueRow label="When Someone Stalls" value={s.stall_policy} choices={STALL} onChange={(v) => set({ stall_policy: v })} />
            <SettingSwitchRow label="Play the Next Episode" checked={s.auto_next} onChange={(v) => set({ auto_next: v })} />
            <SettingValueRow label="Who Can Add Titles" value={s.queue_adds} choices={QUEUE_ADDS} onChange={(v) => set({ queue_adds: v })} />
          </SettingGroup>
          <SettingGroup title="Waiting" footer="The room waits this long for a slow member, then plays on.">
            <SettingValueRow label="Wait for Slow Members" value={String(wait)} choices={waits} onChange={(v) => set({ gate_timeout_ms: Number(v) * 1000 })} />
          </SettingGroup>
        </>
      )}
      {section === 'device' && (
        <>
          <DeviceSection />
          <DebugSection />
        </>
      )}
    </div>
  )
}

export interface SectionTab {
  id: SettingsSection
  label: string
  icon: ReactNode
  /** The section holds only the host's settings: a member who is not the host or acting host does not get it. */
  hostOnly?: boolean
}

export const SETTINGS_TABS: readonly SectionTab[] = [
  { id: 'room', label: 'Room', icon: <WatchTogetherIcon />, hostOnly: true },
  { id: 'playback', label: 'Playback', icon: <PlayIcon />, hostOnly: true },
  { id: 'device', label: 'Device', icon: <SyncIcon /> },
]

/** The sections a member can change: all three for the host and the acting host, only Device for the others. */
export const editableSettingsTabs = (hostLike: boolean): readonly SectionTab[] =>
  hostLike ? SETTINGS_TABS : SETTINGS_TABS.filter((t) => !t.hostOnly)

/** Rail-tabbed settings panel matching the player's PlaybackMenu: left icon rail selects a section, body scrolls its settings. */
export function SettingsView({ onBack }: { onBack: () => void }) {
  const watchTogether = useWatchTogether()!
  const like = isHostLike(watchTogether.room!, findMe(watchTogether.members, watchTogether.memberId))
  const [tab, setTab] = useState<SettingsSection>('room')
  const rail = useRef<HTMLDivElement>(null)
  const inSheet = useSheetHead({ title: 'Room Settings', back: onBack })
  const tabs = editableSettingsTabs(like)
  const active = tabs.find((t) => t.id === tab) ?? tabs[0]!

  const onRailKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    const idx = tabs.findIndex((t) => t.id === active.id)
    const step = event.key === 'ArrowDown' ? 1 : -1
    const next = tabs[(idx + step + tabs.length) % tabs.length]!
    setTab(next.id)
    rail.current?.querySelector<HTMLButtonElement>(`.wt-set-tab[data-tab="${next.id}"]`)?.focus()
  }

  return (
    <section className="wt-set-panel" data-sheet={inSheet || undefined} aria-label="Room Settings">
      <div className="wt-set-rail">
        {!inSheet && (
          <>
            <button type="button" className="wt-set-tab wt-set-back" aria-label="Back" title="Back" onClick={onBack}>
              <BackIcon />
            </button>
            <span className="wt-set-rule" aria-hidden="true" />
          </>
        )}
        {/* eslint-disable-next-line jsx-a11y/interactive-supports-focus -- focus lives on the tab buttons inside the rail */}
        <div ref={rail} className="wt-set-tabs" role="tablist" aria-orientation="vertical" aria-label="Room Settings sections" onKeyDown={onRailKeyDown}>
          {tabs.map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              data-tab={item.id}
              className="wt-set-tab"
              aria-selected={active.id === item.id}
              aria-label={item.label}
              title={item.label}
              onClick={() => setTab(item.id)}
            >
              {item.icon}
            </button>
          ))}
        </div>
      </div>
      <div className="wt-set-body" role="tabpanel" aria-label={active.label}>
        <div className="wt-set-head">
          <span className="wt-set-title">{active.label}</span>
        </div>
        <div className="wt-set-scroll">
          <SettingsFields section={active.id} />
        </div>
      </div>
    </section>
  )
}
