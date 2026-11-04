import { useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { Navigate, useNavigate, useParams } from 'react-router'
import {
  AccountMenu, AppearanceIcon, Backdrop, KeyboardIcon, LibrariesIcon, LockIcon, Panel, PlayIcon, SettingsIcon, Shell, Switch, slideTo,
  TextInput, changePassword, passwordProblem, passwordRefusal, useAuth, useToast, PASSWORD_HINT, type PasswordField,
  type PasswordRefusal,
} from '@kow/shared'
import { APPEARANCE, PLAYBACK } from './plan'
import { SettingsTabs } from './SettingsTabs'
import { loadAdmin } from '../adminChunk'
import { MAX_PINNED_SHORTCUTS, shortcuts as mockShortcuts } from '../home/mock'
import './Preferences.css'

interface Section { key: string; label: string; short?: string; icon: ReactNode; wide?: boolean; body: () => ReactNode }

const SECTIONS: Section[] = [
  { key: 'appearance', label: 'Appearance', icon: <AppearanceIcon />, wide: true, body: () => <Appearance /> },
  { key: 'playback', label: 'Playback', icon: <PlayIcon />, wide: true, body: () => <Playback /> },
  { key: 'shortcuts', label: 'Shortcuts and Pins', short: 'Pins', icon: <LibrariesIcon />, body: () => <Shortcuts /> },
  { key: 'security', label: 'Security', icon: <LockIcon />, body: () => <Security /> },
  { key: 'keyboard', label: 'Keyboard Shortcuts', short: 'Keys', icon: <KeyboardIcon />, body: () => <Keyboard /> },
]

function Appearance() {
  return <SettingsTabs label="Appearance areas" tabs={APPEARANCE} />
}

function Playback() {
  return <SettingsTabs label="Playback areas" tabs={PLAYBACK} />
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

function Security() {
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

const KEYS: [string, string][] = [
  ['/', 'Search (in the admin portal)'],
  ['Esc', 'Close a menu or search'],
  ['↑ ↓', 'Move through a menu'],
  ['Home End', 'Jump to the first or last menu item'],
  ['Enter Space', 'Choose the focused item'],
]

function Keyboard() {
  return (
    <Panel title="Keyboard Shortcuts">
      <dl className="pf-keys">
        {KEYS.map(([key, what]) => (
          <div key={key}><dt><kbd>{key}</kbd></dt><dd>{what}</dd></div>
        ))}
      </dl>
    </Panel>
  )
}

/** The signed-in person's own settings, in the same frame as the admin portal (header, rail, canvas) with only
    their pages. Everything here is per user; what the server does is in the admin portal. */
export function PreferencesPage() {
  const { section } = useParams()
  const navigate = useNavigate()
  const { state } = useAuth()
  const isAdmin = state.status === 'signedIn' && state.user.is_admin
  // Fetch the admin chunk while the page is idle, so the swipe into Administration never waits on the network.
  useEffect(() => {
    if (!isAdmin) return
    const id = window.setTimeout(() => void loadAdmin().catch(() => undefined), 400)
    return () => window.clearTimeout(id)
  }, [isAdmin])
  const current = SECTIONS.find((s) => s.key === section)
  if (!current) return <Navigate to={`/preferences/${SECTIONS[0]!.key}`} replace />
  const admin = isAdmin
  // Only an admin sees the way into the system configuration; it slides over, and the admin chunk is fetched first.
  const openSystem = () => void slideTo(navigate, '/admin/dashboard', 'forward', loadAdmin)
  return (
    <>
      <Backdrop />
      <Shell
        groups={[
          // Administration is its own section, first under "Back to app", and only for an admin.
          ...(admin ? [[{ to: '/admin/dashboard', label: 'Administration', short: 'Admin', icon: <SettingsIcon />, onSelect: openSystem }]] : []),
          SECTIONS.map((s) => ({ to: `/preferences/${s.key}`, label: s.label, short: s.short, icon: s.icon })),
        ]}
        exit={{ href: '#/', label: 'Back to app' }}
        brandHref="#/"
        brandLabel="Back to app"
        account={
          <AccountMenu
            onPreferences={() => navigate('/preferences')}
            onKeyboard={() => navigate('/preferences/keyboard')}
            onSettings={admin ? openSystem : undefined}
          />
        }
      >
        <div className="pf-page" data-wide={current.wide || undefined}>
          <h1>{current.label}</h1>
          {current.body()}
        </div>
      </Shell>
    </>
  )
}
