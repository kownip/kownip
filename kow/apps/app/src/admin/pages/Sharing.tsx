/* The Sharing tab of the Library settings view: the three ways other apps read the library, one section each. */
import { LocalMount } from './LocalMount'
import { StrmExport } from './StrmExport'
import { WebDav } from './WebDav'

/** The tab's body: the .strm export, the WebDAV share and the local mount. */
export function Sharing() {
  return (
    <div className="set-stack">
      <StrmExport />
      <WebDav />
      <LocalMount />
    </div>
  )
}
