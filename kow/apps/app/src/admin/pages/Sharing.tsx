/* The Sharing tab of the Library settings view: the four ways other apps read the library, one section each. */
import { JellyfinApps } from './JellyfinApps'
import { LocalMount } from './LocalMount'
import { StrmExport } from './StrmExport'
import { WebDav } from './WebDav'

/** The tab's body: the .strm export, the WebDAV share, the local mount and Jellyfin apps. */
export function Sharing() {
  return (
    <div className="set-stack">
      <StrmExport />
      <WebDav />
      <LocalMount />
      <JellyfinApps />
    </div>
  )
}
