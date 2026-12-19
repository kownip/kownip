import { useState, type FormEvent, type ReactNode } from 'react'
import { Navigate, useParams } from 'react-router'
import {
  AppearanceIcon, CalendarIcon, GearIcon, LayoutIcon, LockIcon, WatchPartyIcon, PageHeader, Panel, PlayIcon, SettingsArea, Switch,
  TextInput, changePassword, passwordProblem, passwordRefusal, usePhoneLayout, useToast, PASSWORD_HINT, type PasswordField,
  type PasswordRefusal,
} from '@kow/shared'
import { APPEARANCE, LAYOUT, PLAYBACK, type Tab } from './plan'
import { PreferencesShell } from './PreferencesShell'
import { PreferenceTabs, TabSection } from './PreferenceTabs'
import { Passkeys } from './Passkeys'
import { ConnectedApps } from './ConnectedApps'
import { DeviceSignIn } from './DeviceSignIn'
import { LinkedAccounts } from './LinkedAccounts'
import { SettingPreview } from './SettingPreview'
import { SwipeSetting } from './SwipeSettings'
import { SwipeDemo } from './SwipeDemo'
import { WatchPartyPlaceSetting, WatchPartySwitch } from './WatchParty'
import { CalendarSpecialsSwitch, CalendarSwitch, CalendarViewSetting, CalendarWeekStartSetting } from './Calendar'
import { useCalendarEnabled } from '../calendar/settings'
import { useWatchPartyEnabled } from '../watch-party/enabled'
import { useHelpButton } from '../help/helpButton'
import './Preferences.css'

/** A preference page. `lead` says what the page is for on a wide screen; `summary` is the one short sentence a phone
    shows in its place. `narrow` keeps the page to a reading width (a page of panels, not settings sections). */
interface Section {
  key: string; label: string; short?: string; icon: ReactNode; lead: string; summary: string; narrow?: boolean; body: () => ReactNode
}

const SECTIONS: Section[] = [
  {
    key: 'general', label: 'General', icon: <GearIcon />, body: () => <General />,
    lead: 'Everyday behaviour on this device: whether keyboard tips appear, and what a short or long swipe on a list row does.', summary: 'Everyday behaviour on this device.',
  },
  {
    key: 'layout', label: 'Layout', icon: <LayoutIcon />, body: () => <Layout />,
    lead: 'Where things sit on each page: the rows on Home, how a library shows posters and collections, and how a title page is laid out.', summary: 'Where things sit on each page.',
  },
  {
    key: 'appearance', label: 'Appearance', icon: <AppearanceIcon />, body: () => <Appearance />,
    lead: 'How kownip looks on this device: color palette and theme, surface style, poster size, and glass and transparency effects.', summary: 'How kownip looks on this device.',
  },
  {
    key: 'player', label: 'Player', icon: <PlayIcon />, body: () => <Player />,
    lead: 'How the player looks and behaves: the picture, which audio and subtitle languages it picks, and how subtitles look.', summary: 'How the player looks and behaves.',
  },
  {
    key: 'watch-party', label: 'Watch Party', icon: <WatchPartyIcon />, body: () => <WatchParty />,
    lead: 'Watch titles in sync with other people. Turn Watch Party on or off, and choose which bar it sits in on a phone. Saved on this device, for you.', summary: 'Watch titles in sync with other people.',
  },
  {
    key: 'calendar', label: 'Calendar', icon: <CalendarIcon />, body: () => <Calendar />,
    lead: 'See when the next episodes of the series you follow air. Turn the calendar on or off, and choose how it opens. Saved for you, on every device.', summary: 'When the next episodes of your series air.',
  },
  {
    key: 'security', label: 'Sign-in & security', short: 'Security', icon: <LockIcon />, narrow: true, body: () => <Security />,
    lead: 'Keep your account safe: change your password, add or remove passkeys, sign in a TV with a code, link accounts at other services, and sign out apps and devices you no longer use.', summary: 'Password, passkeys, devices, linked accounts and apps.',
  },
]

/** The preference pages, for the phone's More screen. */
export const PREFERENCE_LINKS = SECTIONS.map(({ key, label, icon }) => ({ to: `/preferences/${key}`, label, icon }))

function Layout() {
  return <PreferenceTabs label="Layout pages" tabs={LAYOUT} />
}

function Appearance() {
  return <PreferenceTabs label="Appearance areas" tabs={APPEARANCE} />
}

function General() {
  const help = useHelpButton()
  // One settings section per entry, in this order.
  const sections: Tab[] = [
    {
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
    },
    {
      id: 'swipe-actions',
      label: 'Swipe actions',
      about: 'What a swipe across an episode does on a touch screen. A short swipe runs one action; pull further for the second. Saved on this device.',
      groups: [
        { title: 'Swipe left', demo: <SwipeDemo dir="left" />, rows: [
          { id: 'swipe-left-short', name: 'Short swipe', desc: 'Pull an episode a little to the left.', control: <SwipeSetting slot="left-short" name="Short swipe left" /> },
          { id: 'swipe-left-long', name: 'Long swipe', desc: 'Pull an episode most of the way to the left.', control: <SwipeSetting slot="left-long" name="Long swipe left" /> },
        ] },
        { title: 'Swipe right', demo: <SwipeDemo dir="right" />, rows: [
          { id: 'swipe-right-short', name: 'Short swipe', desc: 'Pull an episode a little to the right.', control: <SwipeSetting slot="right-short" name="Short swipe right" /> },
          { id: 'swipe-right-long', name: 'Long swipe', desc: 'Pull an episode most of the way to the right.', control: <SwipeSetting slot="right-long" name="Long swipe right" /> },
        ] },
      ],
    },
  ]
  return <SettingsArea area="general">{() => sections.map((tab) => <TabSection key={tab.id} tab={tab} />)}</SettingsArea>
}

function WatchParty() {
  const watchPartyOn = useWatchPartyEnabled()
  const phone = usePhoneLayout()
  const tab: Tab = {
    id: 'watch-party',
    label: 'Watch Party',
    about: 'Turn Watch Party on or off in this app.',
    groups: [{ rows: [{
      id: 'watch-party-enabled',
      name: 'Watch Party',
      desc: 'Watch titles in sync with other people. Turning this off leaves the room you\'re in and hides Watch Party in this app.',
      control: <WatchPartySwitch />,
    }, ...(watchPartyOn && phone ? [{
      id: 'watch-party-place',
      name: 'Placement',
      desc: 'Where Watch Party sits on this phone: a tab in the bottom bar, or a button in the top bar beside your profile.',
      control: <WatchPartyPlaceSetting />,
    }] : [])] }],
  }
  return <SettingsArea area="watch-party">{() => <TabSection tab={tab} />}</SettingsArea>
}

function Calendar() {
  const [on] = useCalendarEnabled()
  const phone = usePhoneLayout()
  const tab: Tab = {
    id: 'calendar',
    label: 'Calendar',
    about: 'Turn the calendar on or off, and choose how it opens.',
    groups: [{ rows: [{
      id: 'calendar-enabled',
      name: 'Calendar',
      desc: 'Shows when the next episodes of the series you follow air. Turning this off hides the calendar and its buttons in this app. Your series stay in it.',
      control: <CalendarSwitch />,
    }, ...(on ? [...(phone ? [] : [{
      id: 'calendar-view',
      name: 'View',
      desc: 'How the calendar opens on a wide screen. A phone always shows a small month with a list under it.',
      control: <CalendarViewSetting />,
    }]), {
      id: 'calendar-week-start',
      name: 'Week starts on',
      desc: 'The first day of each week. Automatic follows the language of your browser.',
      control: <CalendarWeekStartSetting />,
    }, {
      id: 'calendar-specials',
      name: 'Show specials',
      desc: 'Includes episodes that are not part of a season, such as a holiday special.',
      control: <CalendarSpecialsSwitch />,
    }] : [])] }],
  }
  return <SettingsArea area="calendar">{() => <TabSection tab={tab} />}</SettingsArea>
}

function Player() {
  return <PreferenceTabs label="Player areas" tabs={PLAYBACK} />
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
      <DeviceSignIn />
      <LinkedAccounts />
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
      <div className="pf-page kow-set-page" data-narrow={current.narrow || undefined}>
        <PageHeader title={current.label} lead={current.lead} summary={current.summary} />
        <div className="pf-body">{current.body()}</div>
      </div>
    </PreferencesShell>
  )
}
