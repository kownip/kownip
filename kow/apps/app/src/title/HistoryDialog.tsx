// The History dialog of a title: what happened to it, newest first, a page at a time. A grab or an import of a
// download can be marked failed: moss blocks the release and searches again.
import { useState } from 'react'
import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query'
import { ConfirmDialog } from '@kow/shared'
import { TitleDialog } from './TitleDialog'
import { refreshAcquisition } from './acquisition'
import { useQualityName } from './qualityNames'
import { episodeCode, historyKey, loadHistory, markFailed, refusalText, type HistoryEntry, type TitleRef } from './titleAdmin'

export const EVENT_NAMES: Record<HistoryEntry['event'], string> = {
  grabbed: 'Grabbed',
  imported: 'Imported',
  upgraded: 'Upgraded',
  download_failed: 'Download failed',
  import_failed: 'Import failed',
  file_deleted: 'File deleted',
  file_renamed: 'File renamed',
  file_moved: 'File moved',
  health_check_failed: 'Health check failed',
  health_check_repaired: 'Repaired from PAR2',
  source_removed: 'Source removed',
}

/** moss marks failed only a grab or an import of a download (a row with a grab). */
export const canMarkFailed = (e: HistoryEntry) => (e.event === 'grabbed' || e.event === 'imported') && !!e.grab_id

const when = (iso: string) => new Date(iso).toLocaleString(undefined, { month: 'short', day: 'numeric', year: 'numeric', hour: 'numeric', minute: '2-digit' })

export function HistoryDialog({ title, onClose }: { title: TitleRef; onClose: () => void }) {
  const qualityName = useQualityName()
  const client = useQueryClient()
  const key = historyKey(title)
  const history = useInfiniteQuery({
    queryKey: key,
    queryFn: ({ pageParam }) => loadHistory(title, pageParam),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (page) => page.next_cursor ?? undefined,
  })
  const [asking, setAsking] = useState<HistoryEntry | null>(null)
  const [pending, setPending] = useState(false)
  const [refusal, setRefusal] = useState<string | null>(null)

  const fail = async (entry: HistoryEntry) => {
    setPending(true)
    try {
      await markFailed(entry.id)
      setAsking(null)
      setRefusal(null)
      void refreshAcquisition(client)
      await client.invalidateQueries({ queryKey: key })
    } catch (err) {
      setAsking(null)
      setRefusal(refusalText(err, "Couldn't mark the download failed"))
    } finally {
      setPending(false)
    }
  }

  const rows = history.data?.pages.flatMap((p) => p.items) ?? []
  let body
  if (history.isError) body = <p className="tdf-note" role="alert">The history could not be loaded.</p>
  else if (history.isPending) body = <p className="tdf-note">Loading…</p>
  else if (rows.length === 0) body = <p className="tdf-note">Nothing has happened to this title yet.</p>
  else body = (
    <ul className="tdh" aria-label="History">
      {rows.map((e) => (
        <li key={e.id} className="tdh-row" data-material="well">
          <div className="tdh-head">
            <span className="tdh-event" data-event={e.event}>{EVENT_NAMES[e.event] ?? e.event}</span>
            {e.episode && e.episode.season != null && e.episode.number != null && <span className="tdh-ep">{episodeCode(e.episode.season, e.episode.number)}</span>}
            <time className="tdh-when" dateTime={e.created_at}>{when(e.created_at)}</time>
          </div>
          {e.source_title && <p className="tdh-source">{e.source_title}</p>}
          {(e.quality || canMarkFailed(e)) && (
            <div className="tdh-foot">
              {e.quality && <span className="tdh-quality">{qualityName(e.quality)}</span>}
              {canMarkFailed(e) && <button type="button" className="btn tdh-fail" onClick={() => { setRefusal(null); setAsking(e) }}>Mark failed</button>}
            </div>
          )}
        </li>
      ))}
    </ul>
  )

  return (
    <TitleDialog title="History" description={title.title} onClose={onClose}
      footer={<>
        {refusal && <p className="tdf-error drawer-foot-start" role="alert">{refusal}</p>}
        {history.hasNextPage && <button type="button" className="btn" disabled={history.isFetchingNextPage} onClick={() => void history.fetchNextPage()}>{history.isFetchingNextPage ? 'Loading…' : 'Load more'}</button>}
        <button type="button" className="btn" onClick={onClose}>Close</button>
      </>}>
      {body}
      {asking && (
        <ConfirmDialog title="Mark failed?" tone="danger" confirmLabel="Mark failed" pending={pending} onConfirm={() => void fail(asking)} onCancel={() => setAsking(null)}>
          <p>kownip blocks this release and searches again.{asking.event === 'imported' ? ' The imported files stay on disk.' : ''}</p>
          {asking.source_title && <p className="tdh-source">{asking.source_title}</p>}
        </ConfirmDialog>
      )}
    </TitleDialog>
  )
}
