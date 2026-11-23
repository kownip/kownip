import { Surface, useServerInfo } from '@kow/shared'
import { Link } from '../router'

const state = (on: boolean | undefined) =>
  on === undefined ? { label: 'Unknown', tone: 'neutral' } : on ? { label: 'On', tone: 'positive' } : { label: 'Off', tone: 'neutral' }

/** What the sign-in settings turn on now, as moss reports it. moss applies a change at once, so this follows a save. */
export function SignInStatus() {
  const info = useServerInfo()
  const passkeys = state(info.data?.passkeys)
  const apps = state(info.data?.oidc_provider)
  return (
    <Surface variant="panel" className="set-panel">
      <ul className="set-rows" aria-label="Sign-in status">
        <li className="set-row">
          <div className="set-text">
            <span className="set-namerow">
              <span className="set-name">Passkeys</span>
              <span className={`pill ${passkeys.tone}`}>{passkeys.label}</span>
            </span>
            <span className="set-desc">
              {info.data && (info.data.passkeys
                ? 'People can add passkeys in Preferences and sign in with them.'
                : 'To turn on: set Passkeys to On, and set a public URL with a host name (https, or localhost). An IP address cannot have passkeys.')}
            </span>
          </div>
        </li>
        <li className="set-row">
          <div className="set-text">
            <span className="set-namerow">
              <span className="set-name">Sign in to other apps</span>
              <span className={`pill ${apps.tone}`}>{apps.label}</span>
            </span>
            <span className="set-desc">
              {info.data && (info.data.oidc_provider
                ? <>Other apps can sign people in through kownip. Add them on the <Link to="/apps">Apps</Link> page.</>
                : 'To turn on: set a public URL that uses https, or is localhost.')}
            </span>
          </div>
        </li>
      </ul>
    </Surface>
  )
}
