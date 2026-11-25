// The admin phone top bar's right slot: the download queue. A count shows what is downloading and a dot what needs a
// look; a tap opens the queue in a bottom sheet, with the Download page's own Remove action and a way to the full page.
import { useState } from 'react'
import { ChevronIcon, DotsIcon, DownloadIcon, Drawer, Menu, TrashIcon } from '@kow/shared'
import { useQueue } from '../api/acquisition'
import { duration, progress, queueStatus, useQueueRemove } from '../pages/AcquisitionDownloads'
import { DOWNLOAD_PATH } from './navItems'
import { useNavigate } from '../router'
import './DownloadsButton.css'

type Entry = NonNullable<ReturnType<typeof useQueue>['data']>['items'][number]

/** A download that needs a look: the client reports a failure or a warning, or kownip cannot reach the client. */
export const needsLook = (e: Entry) => e.live?.status === 'failed' || e.live?.status === 'warning' || !!e.client_error
const downloading = (e: Entry) => e.live?.status === 'downloading'

function QueueRow({ e, onRemove }: { e: Entry; onRemove: () => void }) {
  const live = e.live
  const done = live?.total_bytes ? (live.total_bytes - (live.remaining_bytes ?? 0)) / live.total_bytes : undefined
  const facts = [queueStatus(e), progress(e), duration(live?.eta_seconds) && `${duration(live?.eta_seconds)} left`].filter(Boolean).join(' · ')
  return (
    <li className="dl-row" data-look={needsLook(e) || undefined}>
      <div className="dl-text">
        <b>{e.release_title}</b>
        <span>{[e.quality, e.client_name].filter(Boolean).join(' · ')}</span>
        {done !== undefined && <i className="dl-bar" aria-hidden="true"><i style={{ width: `${Math.floor(done * 100)}%` }} /></i>}
        <span className="dl-facts">{facts}</span>
      </div>
      <Menu label={`Actions for ${e.release_title}`} triggerLabel={`Actions for ${e.release_title}`} triggerClassName="icon-btn" alignStart={false}
        items={[{ label: 'Remove…', icon: <TrashIcon />, onSelect: onRemove }]}><DotsIcon /></Menu>
    </li>
  )
}

export function DownloadsButton() {
  const queueQ = useQueue()
  const navigate = useNavigate()
  const removal = useQueueRemove()
  const [open, setOpen] = useState(false)
  const items = queueQ.data?.items ?? []
  const active = items.filter(downloading).length
  const look = items.some(needsLook)
  const label = `Downloads${active ? `, ${active} downloading` : ''}${look ? ', needs a look' : ''}`
  return (
    <>
      <button type="button" className="icon-btn dl-btn" aria-label="Downloads" title={label} aria-haspopup="dialog" onClick={() => setOpen(true)}>
        <DownloadIcon />
        {active > 0 && <span className="dl-badge" aria-hidden="true">{active}</span>}
        {look && <i className="dl-dot" aria-hidden="true" />}
      </button>
      {open && (
        <Drawer variant="bottom" size="tall" title="Downloads" onClose={() => setOpen(false)} className="dl-sheet">
          {queueQ.isPending ? <p className="dl-note" role="status">Loading…</p>
            : items.length === 0 ? <p className="dl-note">Nothing is downloading.</p>
            : <ul className="dl-list" aria-label="Queue" data-material="panel">{items.map((e) => <QueueRow key={e.id} e={e} onRemove={() => removal.ask(e)} />)}</ul>}
          <button type="button" className="dl-all" onClick={() => { setOpen(false); navigate(DOWNLOAD_PATH) }}><span>See all</span><ChevronIcon /></button>
          {removal.dialog}
        </Drawer>
      )}
    </>
  )
}
