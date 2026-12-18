/* The Sharing tab of the Library settings view: the four ways other apps read the library, and the one way they add
   Usenet downloads (only while acquisition is on), one section each. */
import { useAcquisition } from '@kow/shared'
import { JellyfinApps } from './JellyfinApps'
import { LocalMount } from './LocalMount'
import { SabnzbdApps } from './SabnzbdApps'
import { StrmExport } from './StrmExport'
import { WebDav } from './WebDav'

/** The tab's body: the .strm export, the WebDAV share, the local mount, Jellyfin apps and SABnzbd apps. */
export function Sharing() {
  const acquisition = useAcquisition()
  return (
    <div className="set-stack">
      <StrmExport />
      <WebDav />
      <LocalMount />
      <JellyfinApps />
      {acquisition && <SabnzbdApps />}
    </div>
  )
}
