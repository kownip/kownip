import { passkeysOn, passwordsOn, SettingsGroup, SettingsRow, useServerInfo } from '@kow/shared'
import { SECURITY_APPS } from '../components/navItems'
import { Link } from '../router'

const state = (on: boolean | undefined) =>
  on === undefined ? { label: 'Unknown', tone: 'neutral' } : on ? { label: 'On', tone: 'positive' } : { label: 'Off', tone: 'neutral' }

/** What the sign-in settings turn on now, as moss reports it. moss applies a change at once, so this follows a save. */
export function SignInStatus() {
  const info = useServerInfo()
  const passkeys = state(passkeysOn(info.data))
  const passwords = state(passwordsOn(info.data))
  const apps = state(info.data?.oidc_provider)
  return (
    <SettingsGroup label="Sign-in status">
      <SettingsRow
        name="Passkeys"
        badge={<span className={`pill ${passkeys.tone}`}>{passkeys.label}</span>}
        desc={info.data && (passkeysOn(info.data)
          ? 'People can add passkeys in Preferences and sign in with them.'
          : 'To turn on: set Sign-in methods to both or passkey, and set a public URL with a host name (https, or localhost). An IP address cannot have passkeys.')}
      />
      <SettingsRow
        name="Passwords"
        badge={<span className={`pill ${passwords.tone}`}>{passwords.label}</span>}
        desc={info.data && (passwordsOn(info.data)
          ? 'People can sign in with a username and password.'
          : 'Sign-in methods is set to passkey. People sign in with a passkey or a sign-in link.')}
      />
      <SettingsRow
        name="Sign in to other apps"
        badge={<span className={`pill ${apps.tone}`}>{apps.label}</span>}
        desc={info.data && (info.data.oidc_provider
          ? <>Other apps can sign people in through kownip. Add them on the <Link to={SECURITY_APPS}>Apps</Link> tab.</>
          : 'To turn on: set a public URL that uses https, or is localhost.')}
      />
    </SettingsGroup>
  )
}
