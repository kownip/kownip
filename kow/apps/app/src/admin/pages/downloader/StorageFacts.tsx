import type { UsenetSnapshot } from '../../api/queries/downloader'
import { bytes } from '../acquisition/queueModel'
import { count } from './downloaderModel'

/** The article cache's hit rate, or null before the first read. */
const hitRate = (hits: number, misses: number) => (hits + misses > 0 ? Math.round((hits / (hits + misses)) * 100) : null)

/** What a Usenet downloader keeps: the article cache, which every downloader shares (an article is the same bytes
    whoever fetched it), and in download mode its working folder. */
export function StorageFacts({ usenet: u }: { usenet: UsenetSnapshot }) {
  const { used_bytes: used, capacity_bytes: capacity, hits, misses } = u.cache
  const rateNow = hitRate(hits, misses)
  const full = capacity > 0 ? Math.min(100, (used / capacity) * 100) : 0
  return (
    <div className="dlr-storage">
      <dl className="dlr-facts">
        <div>
          <dt>In memory</dt>
          <dd>{bytes(used)} of {bytes(capacity)}</dd>
        </div>
        <div>
          <dt>Found in the cache</dt>
          <dd>
            {rateNow == null ? <span className="dlr-faint">No reads yet</span> : `${rateNow}%`}
            {rateNow != null && <span className="dlr-sub">{count(hits)} found · {count(misses)} not</span>}
          </dd>
        </div>
        {u.mode === 'download' && (
          <div className="dlr-fact-wide">
            <dt>Working folder</dt>
            <dd><code className="dlr-path">{u.working_folder}</code></dd>
          </div>
        )}
      </dl>
      <span className="dlr-meter" role="meter" aria-label="Article cache in use" aria-valuemin={0} aria-valuemax={capacity} aria-valuenow={Math.min(used, capacity)}>
        <span className="dlr-meter-busy" style={{ width: `${full}%` }} />
      </span>
      <p className="dlr-about">Articles kept in memory, so a second read does not ask the provider again. Every downloader shares them.</p>
    </div>
  )
}
