import { SettingsGroup, SettingsRow } from '@kow/shared'
import { useFastStart } from '../../api/queries/downloadClients'
import type { Downloader, UsenetSnapshot } from '../../api/queries/downloader'
import { bytes } from '../acquisition/queueModel'
import { count, listText } from './downloaderModel'
import { FAST_START_DEFAULTS, PREFETCH_DEFAULTS } from './settings/settingsModel'
import { ArticleCache } from './StatusTab'

/** What an on-demand downloader keeps so that playback starts at once: the shared article cache, its own fast start
    store, and what it reads ahead. `onSettings` opens the Streaming settings, where these are changed. */
export function CacheTab({ client, usenet, onSettings }: { client: Downloader; usenet: UsenetSnapshot; onSettings: () => void }) {
  const store = useFastStart(client.id).data
  const prefetch = { ...PREFETCH_DEFAULTS, ...client.prefetch }
  const fastStart = { ...FAST_START_DEFAULTS, ...client.fast_start }.fast_start
  const ahead = [
    prefetch.prefetch_continue && 'Continue Watching',
    prefetch.prefetch_next_episode && 'the next episode',
    prefetch.prefetch_hover && 'a title under the pointer',
    prefetch.prefetch_title_open && 'a title page that opens',
  ].filter((x): x is string => !!x)
  const change = <button type="button" className="btn" onClick={onSettings}>Change</button>
  return (
    <div className="dlr-status">
      <ArticleCache usenet={usenet} />

      <SettingsGroup title="Fast start" label="Fast start">
        <SettingsRow name="Store" desc="The start and end of played files, kept on this server's disk.">
          <span className="dlr-value">
            {!store ? <span className="dlr-faint">Not known</span> : !store.enabled ? <span className="dlr-faint">Off</span> : `${bytes(store.bytes_used)} of ${bytes(store.bytes_limit)}`}
          </span>
        </SettingsRow>
        {store?.enabled && (
          <SettingsRow name="Files" desc="Files with stored bytes, and those read ahead that no one played yet.">
            <span className="dlr-hits">
              <span className="dlr-value">{count(store.entries)}</span>
              <span className="dlr-faint">{count(store.ahead_entries)} read ahead</span>
            </span>
          </SettingsRow>
        )}
        {store?.enabled && store.running && (
          <SettingsRow name="Read from the store" desc="Bytes streams read from the store since the downloader started, against bytes from the provider.">
            <span className="dlr-hits">
              <span className="dlr-value">{bytes(store.hits_bytes)}</span>
              <span className="dlr-faint">{bytes(store.miss_bytes)} from the provider</span>
            </span>
          </SettingsRow>
        )}
      </SettingsGroup>

      <SettingsGroup title="Read-ahead" label="Read-ahead">
        <SettingsRow name="Reads ahead" desc={!fastStart ? 'Nothing: read-ahead needs fast start, which is off.' : ahead.length > 0 ? `For ${listText(ahead)}.` : 'Nothing: every read-ahead is off.'}>
          {change}
        </SettingsRow>
      </SettingsGroup>
    </div>
  )
}
