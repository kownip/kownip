import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { BackIcon, BugIcon, LoungeIcon, PlayIcon, SettingGroup, SettingRow, SettingStepperRow, SettingSwitchRow, SettingValueRow, SyncIcon, TextInput, isCommitEnter } from '@kow/shared'
import { isHostLike, findMe } from '../roster'
import type { Settings } from '../protocol'
import { useLounge } from '../useLounge'
import { setLoungePrefs, useLoungePrefs } from '../prefs'
import { useSheetHead } from './sheetHead'

/* ---- settings ---- */

export type SettingsSection = 'room' | 'playback' | 'sync' | 'debug'

const CONTROL = [{ value: 'everyone', label: 'Everyone' }, { value: 'host', label: 'Host only' }] as const

const CONTROL_NOTE = { everyone: 'Everyone can play, pause and seek.', host: 'Only the host and the acting host can play, pause and seek.' }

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

const PLACES = [{ value: 'player', label: 'Player' }, { value: 'menu', label: 'Lounge menu' }] as const

/** This device's own sync settings: any member changes them, and they stay on this device. */
function DeviceSection({ hideTitle }: { hideTitle?: boolean }) {
  const p = useLoungePrefs()
  return (
    <SettingGroup title={hideTitle ? undefined : 'This device'} footer="Small gaps to the room close without a seek: the video plays up to 5% faster or slower. Off: a seek closes them.">
      <SettingSwitchRow label="Smooth catch-up" checked={p.nudge} onChange={(v) => setLoungePrefs({ nudge: v })} />
    </SettingGroup>
  )
}

/** Opt-in debug readouts for this device only. */
function DebugSection({ hideTitle }: { hideTitle?: boolean }) {
  const p = useLoungePrefs()
  const anyOn = p.showRoomTime || p.showDelta || p.showSyncMeter
  return (
    <SettingGroup title={hideTitle ? undefined : 'Debug'} footer="The gap and meter show this device against the room: + ahead (rushing), − behind (dragging).">
      <SettingSwitchRow label="Show Lounge Room time" checked={p.showRoomTime} onChange={(v) => setLoungePrefs({ showRoomTime: v })} />
      <SettingSwitchRow label="Show time gap" checked={p.showDelta} onChange={(v) => setLoungePrefs({ showDelta: v })} />
      <SettingSwitchRow label="Show sync meter" checked={p.showSyncMeter} onChange={(v) => setLoungePrefs({ showSyncMeter: v })} />
      <SettingValueRow label="Show them in" value={p.timePlace} choices={PLACES} disabled={!anyOn} onChange={(v) => setLoungePrefs({ timePlace: v })} />
    </SettingGroup>
  )
}

/** The room's settings as grouped lists. Pass `section` to render one section (used by the rail view and dedicated
    mobile pages); omit it to render all sections stacked. Pass `hideReadOnly` on mobile so guests only see settings
    they can actually change. */
export function SettingsFields({ section, hideReadOnly }: { section?: SettingsSection; hideReadOnly?: boolean }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const s = room.settings
  const me = findMe(lounge.members, lounge.memberId)
  const like = isHostLike(room, me)
  const [name, setName] = useState(s.name)
  const [seen, setSeen] = useState(s.name)
  if (s.name !== seen) { setSeen(s.name); setName(s.name) }
  const set = (settings: Partial<Settings>) => lounge.send({ t: 'set_settings', ...settings })
  const saveName = () => { const t = name.trim(); if (t && t !== s.name) set({ name: t }) }
  const [limit, stepLimit] = useStepped(s.max_members, (v) => set({ max_members: v }))
  const wait = Math.round(s.gate_timeout_ms / 1000)
  const waits = (WAITS.includes(wait) ? WAITS : [...WAITS, wait].sort((x, y) => x - y)).map((n) => ({ value: String(n), label: `${n} s` }))

  const show = (id: SettingsSection) => !section || section === id
  const showHostFields = like || !hideReadOnly
  const showHostHint = !like && !hideReadOnly && (show('room') || show('playback') || show('sync'))

  return (
    <div className="lg-settings">
      {show('sync') && !section && <DeviceSection />}
      {show('debug') && !section && <DebugSection />}
      {showHostHint && <p className="lg-hint">Only the host can change the room settings.</p>}
      {show('room') && showHostFields && (
        <>
          <SettingGroup title={section ? undefined : 'Room'}>
            <SettingRow label="Name">
              <TextInput className="lg-name-input" aria-label="Name" value={name} maxLength={40} readOnly={!like} onChange={(e) => setName(e.target.value)} onBlur={saveName} onKeyDown={(e) => { if (isCommitEnter(e)) saveName() }} />
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Joining" footer={ACCESS_NOTE[s.access]}>
            <SettingValueRow label="Who can join" value={s.access} choices={ACCESS} disabled={!like} onChange={(v) => set({ access: v })} />
            <SettingStepperRow label="Member limit" value={limit} min={MEMBER_LIMIT.min} max={MEMBER_LIMIT.max} disabled={!like} onChange={stepLimit} />
          </SettingGroup>
        </>
      )}
      {show('playback') && showHostFields && (
        <SettingGroup title={section ? undefined : 'Playback'} footer={`${CONTROL_NOTE[s.control]} ${STALL_NOTE[s.stall_policy]}`}>
          <SettingValueRow label="Who controls playback" value={s.control} choices={CONTROL} disabled={!like} onChange={(v) => set({ control: v })} />
          <SettingValueRow label="When someone stalls" value={s.stall_policy} choices={STALL} disabled={!like} onChange={(v) => set({ stall_policy: v })} />
          <SettingSwitchRow label="Play the next episode" checked={s.auto_next} disabled={!like} onChange={(v) => set({ auto_next: v })} />
        </SettingGroup>
      )}
      {show('sync') && (
        <>
          {showHostFields && (
            <SettingGroup title="Waiting" footer="The room waits this long for a slow member, then plays on.">
              <SettingValueRow label="Wait for slow members" value={String(wait)} choices={waits} disabled={!like} onChange={(v) => set({ gate_timeout_ms: Number(v) * 1000 })} />
            </SettingGroup>
          )}
          {section === 'sync' && <DeviceSection hideTitle={!showHostFields} />}
        </>
      )}
      {show('debug') && section === 'debug' && <DebugSection hideTitle />}
    </div>
  )
}

export interface SectionTab {
  id: SettingsSection
  label: string
  icon: ReactNode
  /** True when the section contains only host-controlled settings (hidden for guests on mobile). */
  hostOnly?: boolean
}

export const SETTINGS_TABS: readonly SectionTab[] = [
  { id: 'room', label: 'Room', icon: <LoungeIcon />, hostOnly: true },
  { id: 'playback', label: 'Playback', icon: <PlayIcon />, hostOnly: true },
  { id: 'sync', label: 'Sync', icon: <SyncIcon /> },
  { id: 'debug', label: 'Debug', icon: <BugIcon /> },
]

/** The settings sections a user can actually edit (all 4 for host/acting host, Sync + Debug for guests). */
export const editableSettingsTabs = (hostLike: boolean): readonly SectionTab[] =>
  hostLike ? SETTINGS_TABS : SETTINGS_TABS.filter((t) => !t.hostOnly)

/** Rail-tabbed settings panel matching the player's PlaybackMenu: left icon rail selects a section, body scrolls its settings. */
export function SettingsView({ onBack }: { onBack: () => void }) {
  const lounge = useLounge()!
  const like = isHostLike(lounge.room!, findMe(lounge.members, lounge.memberId))
  const [tab, setTab] = useState<SettingsSection>('room')
  const rail = useRef<HTMLDivElement>(null)
  const inSheet = useSheetHead({ title: 'Room settings', back: onBack })
  const tabs = inSheet ? editableSettingsTabs(like) : SETTINGS_TABS
  const active = tabs.find((t) => t.id === tab) ?? tabs[0]!

  const onRailKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    const idx = tabs.findIndex((t) => t.id === active.id)
    const step = event.key === 'ArrowDown' ? 1 : -1
    const next = tabs[(idx + step + tabs.length) % tabs.length]!
    setTab(next.id)
    rail.current?.querySelector<HTMLButtonElement>(`.lg-set-tab[data-tab="${next.id}"]`)?.focus()
  }

  return (
    <section className="lg-set-panel" data-sheet={inSheet || undefined} aria-label="Room settings">
      <div className="lg-set-rail">
        {!inSheet && (
          <>
            <button type="button" className="lg-set-tab lg-set-back" aria-label="Back" title="Back" onClick={onBack}>
              <BackIcon />
            </button>
            <span className="lg-set-rule" aria-hidden="true" />
          </>
        )}
        {/* eslint-disable-next-line jsx-a11y/interactive-supports-focus -- focus lives on the tab buttons inside the rail */}
        <div ref={rail} className="lg-set-tabs" role="tablist" aria-orientation="vertical" aria-label="Room settings sections" onKeyDown={onRailKeyDown}>
          {tabs.map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              data-tab={item.id}
              className="lg-set-tab"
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
      <div className="lg-set-body" role="tabpanel" aria-label={active.label}>
        <div className="lg-set-head">
          <span className="lg-set-title">{active.label}</span>
        </div>
        <div className="lg-set-scroll">
          <SettingsFields section={active.id} hideReadOnly={inSheet} />
        </div>
      </div>
    </section>
  )
}
