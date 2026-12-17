import { SettingsGroup, SettingsRow } from '@kow/shared'
import type { UsenetSnapshot } from '../../api/queries/downloader'
import { bytes } from '../acquisition/queueModel'
import { count } from './downloaderModel'

/** The article cache's hit rate, or null before the first read. */
const hitRate = (hits: number, misses: number) => (hits + misses > 0 ? Math.round((hits / (hits + misses)) * 100) : null)

/** What the Usenet downloader is doing inside, read only: the streams and downloads it serves, its article cache, and
    its folder. */
export function StatusTab({ usenet: u }: { usenet: UsenetSnapshot }) {
  const { used_bytes: used, capacity_bytes: capacity, hits, misses } = u.cache
  const rateNow = hitRate(hits, misses)
  const full = capacity > 0 ? Math.min(100, (used / capacity) * 100) : 0
  return (
    <div className="dlr-status">
      <SettingsGroup title="Activity" label="Activity">
        <SettingsRow name="Streams" desc="Titles that play straight from Usenet now.">
          <span className="dlr-value">{count(u.activity.streams)}</span>
        </SettingsRow>
        <SettingsRow name="Downloads" desc="Jobs that fetch articles now.">
          <span className="dlr-value">{count(u.activity.downloads)}</span>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title="Article cache" label="Article cache">
        <SettingsRow name="In use" desc="Articles kept in memory, so a second read does not ask the server again.">
          <span className="dlr-cache">
            <span className="dlr-value">{bytes(used)} of {bytes(capacity)}</span>
            <span className="dlr-meter" role="meter" aria-label="Article cache in use" aria-valuemin={0} aria-valuemax={capacity} aria-valuenow={Math.min(used, capacity)}>
              <span className="dlr-meter-busy" style={{ width: `${full}%` }} />
            </span>
          </span>
        </SettingsRow>
        <SettingsRow name="Found in the cache" desc="Reads the cache answered, against reads that went to a server.">
          <span className="dlr-hits">
            <span className="dlr-value">{rateNow == null ? <span className="dlr-faint">No reads yet</span> : `${rateNow}%`}</span>
            {rateNow != null && <span className="dlr-faint">{count(hits)} found · {count(misses)} not</span>}
          </span>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title="Folder" label="Folder">
        <SettingsRow name="Working folder" desc="Where downloads are put together before kownip adds them to the library.">
          <code className="dlr-path">{u.working_folder}</code>
        </SettingsRow>
        <SettingsRow name="Free space" desc="Space left on the disk of that folder.">
          <span className="dlr-value">{u.free_bytes == null ? <span className="dlr-faint">Not known</span> : bytes(u.free_bytes)}</span>
        </SettingsRow>
      </SettingsGroup>
    </div>
  )
}
