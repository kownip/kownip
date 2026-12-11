import { useEffect, useRef, useState } from 'react'
import { SettingGroup, SettingRow, SettingStepperRow, SettingSwitchRow, SettingValueRow, TextInput, isCommitEnter } from '@kow/shared'
import { isHostLike, findMe } from '../roster'
import type { Settings } from '../protocol'
import { useLounge } from '../useLounge'
import { setLoungePrefs, useLoungePrefs } from '../prefs'
import { Head } from './sheetHead'

/* ---- settings ---- */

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

/** The room's settings as a grouped list: the name, then Playback, Joining and Waiting. A change is sent at once (the
    name when it is left or Enter is pressed; the member limit when the steps stop). Only the host and the acting host
    can change them. */
export function SettingsFields() {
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

  return (
    <div className="lg-settings">
      <DeviceSettings />
      {!like && <p className="lg-hint">Only the host can change the room settings.</p>}
      <SettingGroup title="Room">
        <SettingRow label="Name">
          <TextInput className="lg-name-input" aria-label="Name" value={name} maxLength={40} readOnly={!like} onChange={(e) => setName(e.target.value)} onBlur={saveName} onKeyDown={(e) => { if (isCommitEnter(e)) saveName() }} />
        </SettingRow>
      </SettingGroup>
      <SettingGroup title="Playback" footer={`${CONTROL_NOTE[s.control]} ${STALL_NOTE[s.stall_policy]}`}>
        <SettingValueRow label="Who controls playback" value={s.control} choices={CONTROL} disabled={!like} onChange={(v) => set({ control: v })} />
        <SettingValueRow label="When someone stalls" value={s.stall_policy} choices={STALL} disabled={!like} onChange={(v) => set({ stall_policy: v })} />
        <SettingSwitchRow label="Play the next episode" checked={s.auto_next} disabled={!like} onChange={(v) => set({ auto_next: v })} />
      </SettingGroup>
      <SettingGroup title="Joining" footer={ACCESS_NOTE[s.access]}>
        <SettingValueRow label="Who can join" value={s.access} choices={ACCESS} disabled={!like} onChange={(v) => set({ access: v })} />
        <SettingStepperRow label="Member limit" value={limit} min={MEMBER_LIMIT.min} max={MEMBER_LIMIT.max} disabled={!like} onChange={stepLimit} />
      </SettingGroup>
      <SettingGroup title="Waiting" footer="The room waits this long for a slow member, then plays on.">
        <SettingValueRow label="Wait for slow members" value={String(wait)} choices={waits} disabled={!like} onChange={(v) => set({ gate_timeout_ms: Number(v) * 1000 })} />
      </SettingGroup>
    </div>
  )
}

const PLACES = [{ value: 'player', label: 'Player' }, { value: 'menu', label: 'Lounge menu' }] as const

/** This device's own Lounge settings: any member changes them, and they stay on this device. */
function DeviceSettings() {
  const p = useLoungePrefs()
  return (
    <>
      <SettingGroup title="This device" footer="Small gaps to the room close without a seek: the video plays up to 5% faster or slower. Off: a seek closes them.">
        <SettingSwitchRow label="Speed up or slow down to catch up" checked={p.nudge} onChange={(v) => setLoungePrefs({ nudge: v })} />
      </SettingGroup>
      <SettingGroup title="Debug" footer="The gap is this device against the room: + is ahead, − is behind.">
        <SettingSwitchRow label="Show Lounge Room time" checked={p.showRoomTime} onChange={(v) => setLoungePrefs({ showRoomTime: v })} />
        <SettingSwitchRow label="Show time gap" checked={p.showDelta} onChange={(v) => setLoungePrefs({ showDelta: v })} />
        <SettingValueRow label="Show them in" value={p.timePlace} choices={PLACES} disabled={!p.showRoomTime && !p.showDelta} onChange={(v) => setLoungePrefs({ timePlace: v })} />
      </SettingGroup>
    </>
  )
}

export function SettingsView({ onBack }: { onBack: () => void }) {
  return (
    <section className="lg-view" aria-label="Room settings">
      <Head title="Room settings" onBack={onBack} />
      <SettingsFields />
    </section>
  )
}
