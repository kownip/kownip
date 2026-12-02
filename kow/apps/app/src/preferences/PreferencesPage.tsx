import { useState, type FormEvent, type ReactNode } from 'react'
import { Navigate, useParams } from 'react-router'
import {
  AppearanceIcon, GearIcon, LibrariesIcon, LockIcon, Panel, PlayIcon, Switch,
  TextInput, changePassword, passwordProblem, passwordRefusal, useToast, PASSWORD_HINT, type PasswordField,
  type PasswordRefusal,
} from '@kow/shared'
import { APPEARANCE, PLAYBACK } from './plan'
import { PreferencesShell } from './PreferencesShell'
import { SettingsSection, SettingsTabs } from './SettingsTabs'
import { Passkeys } from './Passkeys'
import { ConnectedApps } from './ConnectedApps'
import { SettingPreview } from './SettingPreview'
import { SwipeSetting } from './SwipeSettings'
import { LoungeRoomsSwitch } from './LoungeRooms'
import { useHelpButton } from '../help/helpButton'
import { MAX_PINNED_SHORTCUTS, shortcuts as mockShortcuts } from '../home/mock'
import './Preferences.css'

interface Section { key: string; label: string; short?: string; icon: ReactNode; wide?: boolean; body: () => ReactNode }

const SECTIONS: Section[] = [
  { key: 'general', label: 'General', icon: <GearIcon />, wide: true, body: () => <General /> },
  { key: 'appearance', label: 'Appearance', icon: <AppearanceIcon />, wide: true, body: () => <Appearance /> },
  { key: 'player', label: 'Player', icon: <PlayIcon />, wide: true, body: () => <Player /> },
  { key: 'shortcuts', label: 'Shortcuts and Pins', short: 'Pins', icon: <LibrariesIcon />, body: () => <Shortcuts /> },
  { key: 'security', label: 'Sign-in & security', short: 'Security', icon: <LockIcon />, body: () => <Security /> },
]

/** The preference pages, for the phone's More screen. */
export const PREFERENCE_LINKS = SECTIONS.map(({ key, label, icon }) => ({ to: `/preferences/${key}`, label, icon }))

function Appearance() {
  return <SettingsTabs label="Appearance areas" tabs={APPEARANCE} />
}

function General() {
  const help = useHelpButton()
  return (
    <>
    <SettingsSection standalone tab={{
      id: 'keyboard-tips',
      label: 'Keyboard tips',
      about: 'Control the shortcut tips shown while you use the app.',
      groups: [{ rows: [{
        id: 'show-keyboard-tips',
        name: 'Show keyboard tips',
        desc: 'Show tips for keyboard shortcuts on all your devices.',
        control: <div className="pf-tip-control">
          <Switch label="Show keyboard tips" checked={!help.tipsDisabled} disabled={!help.tipsReady || help.savingTips} onChange={help.setTipsShown} />
          <SettingPreview label="Preview keyboard tip" onClick={() => document.dispatchEvent(new Event('kow:preview-keyboard-tip'))} />
          {help.tipsLoadFailed && <p className="pf-error" role="alert">Could not load this setting. <button type="button" onClick={() => void help.retryTips()}>Try again</button></p>}
          {help.tipsFailed && <p className="pf-error" role="alert">Could not save that. Try again.</p>}
        </div>,
      }] }],
    }} />
    <SettingsSection standalone tab={{
      id: 'swipe-actions',
      label: 'Swipe actions',
      about: 'What a swipe across an episode does on a touch screen. A short swipe runs one action; pull further for the second. Saved on this device.',
      groups: [
        { title: 'Swipe left', rows: [
          { id: 'swipe-left-short', name: 'Short swipe', desc: 'Pull an episode a little to the left.', control: <SwipeSetting slot="left-short" name="Short swipe left" /> },
          { id: 'swipe-left-long', name: 'Long swipe', desc: 'Pull an episode most of the way to the left.', control: <SwipeSetting slot="left-long" name="Long swipe left" /> },
        ] },
        { title: 'Swipe right', rows: [
          { id: 'swipe-right-short', name: 'Short swipe', desc: 'Pull an episode a little to the right.', control: <SwipeSetting slot="right-short" name="Short swipe right" /> },
          { id: 'swipe-right-long', name: 'Long swipe', desc: 'Pull an episode most of the way to the right.', control: <SwipeSetting slot="right-long" name="Long swipe right" /> },
        ] },
      ],
    }} />
    <SettingsSection standalone tab={{
      id: 'lounge-rooms',
      label: 'Lounge Rooms',
      about: 'Watch titles in sync with other people. Saved on this device, for your account only.',
      groups: [{ rows: [{
        id: 'lounge-enabled',
        name: 'Lounge Rooms',
        desc: 'Watch together with others. Turning this off leaves the room you\'re in and hides Lounge Rooms in this app.',
        control: <LoungeRoomsSwitch />,
      }] }],
    }} />
    </>
  )
}

function Player() {
  return <SettingsTabs label="Player areas" tabs={PLAYBACK} />
}

function Shortcuts() {
  const toast = useToast()
  const [pinned, setPinned] = useState(() => new Set(mockShortcuts.filter((s) => s.pinned).map((s) => s.id)))
  const toggle = (id: string, on: boolean) => {
    if (on && pinned.size >= MAX_PINNED_SHORTCUTS) return toast(`You can pin up to ${MAX_PINNED_SHORTCUTS} shortcuts.`)
    const next = new Set(pinned)
    if (on) next.add(id); else next.delete(id)
    setPinned(next) // needs moss: shortcuts are per user
  }
  return (
    <Panel title="Shortcuts and Pins">
      <p className="pf-hint">Pinned shortcuts sit in the bar on Home. You can pin up to {MAX_PINNED_SHORTCUTS}.</p>
      <ul className="pf-list">
        {mockShortcuts.map((s) => (
          <li key={s.id}><Switch label={s.name} checked={pinned.has(s.id)} onChange={(on) => toggle(s.id, on)} /></li>
        ))}
      </ul>
    </Panel>
  )
}

function ChangePassword() {
  const toast = useToast()
  const [form, setForm] = useState({ current: '', next: '', confirm: '' })
  const [refusal, setRefusal] = useState<PasswordRefusal>()
  const [pending, setPending] = useState(false)
  const set = (key: PasswordField) => (e: { target: { value: string } }) => { setForm({ ...form, [key]: e.target.value }); setRefusal(undefined) }
  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (pending) return
    const problem = passwordProblem(form)
    if (problem) return setRefusal(problem)
    setPending(true)
    try {
      await changePassword(form.current, form.next)
      setForm({ current: '', next: '', confirm: '' })
      toast('Password changed. Your other sessions were signed out.')
    } catch (error) {
      setRefusal(passwordRefusal(error))
    }
    setPending(false)
  }
  const field = (name: PasswordField, label: string, hint?: string, autoComplete = 'new-password') => (
    <div className="pf-field">
      <label htmlFor={`pf-${name}`}>{label}</label>
      <TextInput id={`pf-${name}`} type="password" autoComplete={autoComplete} value={form[name]} onChange={set(name)} aria-invalid={refusal?.field === name || undefined} />
      {hint && <span className="pf-hint">{hint}</span>}
      {refusal?.field === name && <p className="pf-error" role="alert">{refusal.text}</p>}
    </div>
  )
  return (
    <Panel title="Change password">
      <form className="pf-form" onSubmit={submit} aria-label="Change password">
        {field('current', 'Current password', undefined, 'current-password')}
        {field('next', 'New password', PASSWORD_HINT)}
        {field('confirm', 'Confirm new password')}
        {refusal && !refusal.field && <p className="pf-error" role="alert">{refusal.text}</p>}
        <button className="btn primary" type="submit" disabled={pending}>{pending ? 'Saving…' : 'Change password'}</button>
      </form>
    </Panel>
  )
}

function Security() {
  // Until the passkey list answers, assume a password: that is the usual case.
  const [hasPassword, setHasPassword] = useState(true)
  return (
    <>
      <Passkeys hasPassword={hasPassword} onHasPassword={setHasPassword} />
      {hasPassword && <ChangePassword />}
      <ConnectedApps />
    </>
  )
}

/** The signed-in person's own settings, in the same frame as the admin portal (header, side rail, canvas) with only
    their pages. Everything here is per user; what the server does is in the admin portal. */
export function PreferencesPage() {
  const { section } = useParams()
  const current = SECTIONS.find((s) => s.key === section)
  if (!current) return <Navigate to="/preferences/appearance" replace />
  return (
    <PreferencesShell
      sections={SECTIONS.map((s) => ({ to: `/preferences/${s.key}`, label: s.label, short: s.short, icon: s.icon }))}
    >
      <div className="pf-page" data-wide={current.wide || undefined}>
        <h1>{current.label}</h1>
        {current.body()}
      </div>
    </PreferencesShell>
  )
}
