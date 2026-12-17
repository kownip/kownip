import { SettingsGroup, SettingsRow } from '@kow/shared'
import type { TorrentSnapshot, UsenetSnapshot } from '../../api/queries/downloader'
import { bytes } from '../acquisition/queueModel'
import { count, rate } from './downloaderModel'

/** The article cache's hit rate, or null before the first read. */
const hitRate = (hits: number, misses: number) => (hits + misses > 0 ? Math.round((hits / (hits + misses)) * 100) : null)

/** What a Usenet downloader is doing inside, read only. In download mode: its downloads, the article cache and its
    folder. On demand: its streams and checks (the cache has a tab of its own there). */
export function UsenetStatusTab({ usenet: u }: { usenet: UsenetSnapshot }) {
  const onDemand = u.mode === 'on_demand'
  return (
    <div className="dlr-status">
      <SettingsGroup title="Activity" label="Activity">
        {onDemand && (
          <SettingsRow name="Streams" desc="Streams reading from your provider now. One served from the fast start store does not count.">
            <span className="dlr-value">{count(u.activity.streams)}</span>
          </SettingsRow>
        )}
        <SettingsRow name={onDemand ? 'Checks' : 'Downloads'} desc={onDemand ? 'Releases checked now, before their files are added to the library.' : 'Jobs that fetch articles now.'}>
          <span className="dlr-value">{count(u.activity.downloads)}</span>
        </SettingsRow>
        <SettingsRow name="Speed" desc="What this downloader receives now, over the last 5 seconds.">
          <span className="dlr-value">{rate(u.rate_bytes_per_second)}</span>
        </SettingsRow>
      </SettingsGroup>

      {!onDemand && <ArticleCache usenet={u} />}

      {!onDemand && (
        <SettingsGroup title="Folder" label="Folder">
          <SettingsRow name="Working folder" desc="Where downloads are put together before kownip adds them to the library.">
            <code className="dlr-path">{u.working_folder}</code>
          </SettingsRow>
          <SettingsRow name="Free space" desc="Space left on the disk of that folder.">
            <span className="dlr-value">{u.free_bytes == null ? <span className="dlr-faint">Not known</span> : bytes(u.free_bytes)}</span>
          </SettingsRow>
        </SettingsGroup>
      )}
    </div>
  )
}

/** The article cache that every downloader shares: an article is the same bytes whoever fetched it. */
export function ArticleCache({ usenet: u }: { usenet: UsenetSnapshot }) {
  const { used_bytes: used, capacity_bytes: capacity, hits, misses } = u.cache
  const rateNow = hitRate(hits, misses)
  const full = capacity > 0 ? Math.min(100, (used / capacity) * 100) : 0
  return (
    <SettingsGroup title="Article cache" label="Article cache">
      <SettingsRow name="In use" desc="Articles kept in memory, so a second read does not ask the provider again. Every downloader shares it.">
        <span className="dlr-cache">
          <span className="dlr-value">{bytes(used)} of {bytes(capacity)}</span>
          <span className="dlr-meter" role="meter" aria-label="Article cache in use" aria-valuemin={0} aria-valuemax={capacity} aria-valuenow={Math.min(used, capacity)}>
            <span className="dlr-meter-busy" style={{ width: `${full}%` }} />
          </span>
        </span>
      </SettingsRow>
      <SettingsRow name="Found in the cache" desc="Reads the cache answered, against reads that went to a provider.">
        <span className="dlr-hits">
          <span className="dlr-value">{rateNow == null ? <span className="dlr-faint">No reads yet</span> : `${rateNow}%`}</span>
          {rateNow != null && <span className="dlr-faint">{count(hits)} found · {count(misses)} not</span>}
        </span>
      </SettingsRow>
    </SettingsGroup>
  )
}

/** What the torrent downloader is doing, read only: its torrents by state and its speeds. */
export function TorrentStatusTab({ torrent: t }: { torrent: TorrentSnapshot }) {
  const by = (state: TorrentSnapshot['torrents'][number]['state']) => t.torrents.filter((j) => j.state === state).length
  return (
    <div className="dlr-status">
      <SettingsGroup title="Activity" label="Activity">
        <SettingsRow name="Torrents" desc="Every torrent this downloader holds.">
          <span className="dlr-value">{count(t.torrents.length)}</span>
        </SettingsRow>
        <SettingsRow name="Downloading" desc="Torrents that fetch pieces now.">
          <span className="dlr-value">{count(by('downloading'))}</span>
        </SettingsRow>
        <SettingsRow name="Seeding" desc="Finished torrents that share their pieces with other peers.">
          <span className="dlr-value">{count(by('seeding'))}</span>
        </SettingsRow>
      </SettingsGroup>
      <SettingsGroup title="Speed" label="Speed">
        <SettingsRow name="Download" desc="What the torrents receive now.">
          <span className="dlr-value">{rate(t.rate_bytes_per_second)}</span>
        </SettingsRow>
        <SettingsRow name="Upload" desc="What the torrents send to other peers now.">
          <span className="dlr-value">{rate(t.upload_bytes_per_second)}</span>
        </SettingsRow>
      </SettingsGroup>
    </div>
  )
}
