/* WebDAV: the library as a read-only share for players and file managers. One switch (KOWNIP_EXPORT_WEBDAV_ENABLED);
   the address is the public URL (or this page's own address) plus /dav/library/. */
import { Fragment, useMemo } from 'react'
import { ErrorPanel, Surface, Switch } from '@kow/shared'
import { useSettings } from '../api/hooks'
import { CopyButton } from '../components/CopyButton'
import { ACCESS_KEYS_PATH } from '../components/navItems'
import { Link } from '../router'
import { davUrl, isHttps, PUBLIC_URL_KEY, WEBDAV_KEY, type TabPanelProps } from './otherAppsModel'
import { OptionRow } from './settingRows'
import { useSettingSaver } from './useSettingSaver'

/** The address with a line-break chance after each slash, so a narrow screen wraps it between path parts. */
const breakAtSlashes = (url: string) => url.split(/(?<=\/)/).map((part, i) => <Fragment key={i}>{part}<wbr /></Fragment>)

/** The page in its tab panel element. */
export function WebDavPanel({ panel }: { panel: TabPanelProps }) {
  return <div {...panel}><WebDav /></div>
}

function WebDav() {
  const settingsQ = useSettings()
  const saver = useSettingSaver()
  const items = settingsQ.data?.items
  const byKey = useMemo(() => new Map((items ?? []).map((s) => [s.key, s])), [items])

  if (settingsQ.isError) return <ErrorPanel error={settingsQ.error} title="Couldn't load the settings" onRetry={() => void settingsQ.refetch()} />
  if (!items) return <p className="oa-loading" role="status">Loading…</p>

  const setting = byKey.get(WEBDAV_KEY)
  const on = String(setting?.value ?? '') === 'true'
  const publicUrl = byKey.get(PUBLIC_URL_KEY)?.value
  const url = davUrl(publicUrl === undefined ? undefined : String(publicUrl), window.location.origin)

  return (
    <div className="set-stack">
      <div className="set-block">
        <div className="set-intro">
          <h2>Share</h2>
          <p>Off, the share does not exist: every request to it gets “not found”.</p>
        </div>
        <Surface variant="panel" className="set-panel">
          <ul className="set-rows">
            <OptionRow name="WebDAV" desc="Share the library over WebDAV." error={saver.errors[WEBDAV_KEY]} saved={saver.savedKey === WEBDAV_KEY}>
              <Switch label={on ? 'On' : 'Off'} checked={on} disabled={saver.saving || setting?.writable === false} onChange={(next) => saver.save(WEBDAV_KEY, next ? 'true' : 'false')} />
            </OptionRow>
          </ul>
        </Surface>
      </div>
      <div className="set-block">
        <div className="set-intro">
          <h2>Connect</h2>
          <p>Add a WebDAV server in the app, with these details.</p>
        </div>
        <Surface variant="panel" className="set-panel oa-connect">
          <dl className="oa-facts">
            <div className="oa-fact">
              <dt>Address</dt>
              <dd className="oa-url">
                <code className="mono" aria-label="WebDAV address">{breakAtSlashes(url)}</code>
                <CopyButton value={url} label="Copy address" />
              </dd>
            </div>
            <div className="oa-fact"><dt>User name</dt><dd>Anything</dd></div>
            <div className="oa-fact"><dt>Password</dt><dd>An access key's secret. <Link to={ACCESS_KEYS_PATH}>Make an access key</Link></dd></div>
          </dl>
          {!isHttps(url) && (
            <p className="oa-warning" role="note">
              This address does not use HTTPS, so the secret goes over the network as plain text. Use it only on a network you trust, or set
              an HTTPS public URL in <Link to="/settings?setting=admin.settings.server.public_url">Settings</Link>.
            </p>
          )}
        </Surface>
      </div>
    </div>
  )
}
