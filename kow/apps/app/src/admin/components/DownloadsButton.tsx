// The admin phone top bar's Downloads chip, drawn like the Watch Party chip: a glass pill. With nothing downloading it is the
// round icon; while something downloads it widens to a progress ring round the icon and "2 · 38%"; a download that needs
// a look gives it the amber edge. A tap opens the queue in a bottom sheet, with the releases that wait before their download
// under it, the Download page's own actions and a way to the full page.
import { useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { ChevronIcon, DotsIcon, DownloadIcon, Drawer, Menu, TrashIcon } from '@kow/shared'
import { useDownloadQueue, type HeldRelease } from '../api/queries/downloads'
import { heldStatus } from '../pages/acquisition/heldModel'
import { progress, providerWait, queueEta, queueStatus, turnWait } from '../pages/acquisition/queueModel'
import { useDownloadNow, useHeldRemove } from '../pages/acquisition/useHeld'
import { useQueueRemove } from '../pages/acquisition/useQueueRemove'
import { DOWNLOAD_PATH } from './navItems'
import { useNavigate } from '../router'
import './DownloadsButton.css'

type Entry = NonNullable<ReturnType<typeof useDownloadQueue>['data']>['items'][number]

/** A download that needs a look: the client reports a failure or a warning, or kownip cannot reach the client. */
export const needsLook = (e: Entry) => e.live?.status === 'failed' || e.live?.status === 'warning' || !!e.client_error
const downloading = (e: Entry) => e.live?.status === 'downloading'

/** How far along the downloads are together, 0 to 1, by bytes; undefined when no download reports its size. */
export function overall(items: Entry[]): number | undefined {
  let total = 0
  let left = 0
  for (const e of items) {
    const t = e.live?.total_bytes
    if (!t) continue
    total += t
    left += e.live?.remaining_bytes ?? 0
  }
  return total ? Math.min(1, Math.max(0, (total - left) / total)) : undefined
}

/** The width of `inner`, followed as it changes, so the pill can ease to it (as the Watch Party pill does). */
function useWidth(inner: RefObject<HTMLElement | null>): number | null {
  const [w, setW] = useState<number | null>(null)
  useLayoutEffect(() => {
    const el = inner.current
    if (!el) return
    const read = () => setW(el.offsetWidth || null)
    read()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(read)
    ro.observe(el)
    return () => ro.disconnect()
  }, [inner])
  return w
}

function QueueRow({ e, onRemove }: { e: Entry; onRemove: () => void }) {
  const live = e.live
  const done = live?.total_bytes && !providerWait(live) && !turnWait(live) ? (live.total_bytes - (live.remaining_bytes ?? 0)) / live.total_bytes : undefined
  const facts = [queueStatus(e), progress(e), queueEta(e) && `${queueEta(e)} left`].filter(Boolean).join(' · ')
  return (
    <li className="dl-row" data-look={needsLook(e) || undefined}>
      <div className="dl-text">
        <b>{e.release_title}</b>
        <span>{[e.quality_name ?? e.quality, e.client_name].filter(Boolean).join(' · ')}</span>
        {done !== undefined && <i className="dl-bar" aria-hidden="true"><i style={{ width: `${Math.floor(done * 100)}%` }} /></i>}
        <span className="dl-about">{facts}</span>
      </div>
      <Menu label={`Actions for ${e.release_title}`} triggerLabel={`Actions for ${e.release_title}`} triggerClassName="icon-btn" alignStart={false}
        items={[{ label: 'Remove…', icon: <TrashIcon />, onSelect: onRemove }]}><DotsIcon /></Menu>
    </li>
  )
}

function HeldRow({ h, onRemove }: { h: HeldRelease; onRemove: () => void }) {
  const now = useDownloadNow()
  const status = heldStatus(h)
  return (
    <li className="dl-row" data-look={status.tone === 'warning' || undefined}>
      <div className="dl-text">
        <b>{h.release_title}</b>
        <span>{[h.quality_name ?? h.quality, h.indexer_name].filter(Boolean).join(' · ')}</span>
        <span className="dl-about">{status.word} · {status.detail}</span>
      </div>
      <Menu label={`Actions for ${h.release_title}`} triggerLabel={`Actions for ${h.release_title}`} triggerClassName="icon-btn" alignStart={false}
        items={[
          { label: 'Download now', icon: <DownloadIcon />, onSelect: () => now.download(h) },
          { label: 'Remove…', icon: <TrashIcon />, onSelect: onRemove },
        ]}><DotsIcon /></Menu>
    </li>
  )
}

export function DownloadsButton() {
  const queueQ = useDownloadQueue()
  const navigate = useNavigate()
  const removal = useQueueRemove()
  const heldRemoval = useHeldRemove()
  const [open, setOpen] = useState(false)
  const items = queueQ.data?.items ?? []
  const held = queueQ.data?.held ?? []
  const active = items.filter(downloading).length
  const look = items.some(needsLook)
  const busy = items.filter(downloading)
  const done = active ? overall(busy) : undefined
  const pct = done === undefined ? undefined : Math.floor(done * 100)
  const label = `Downloads${active ? `, ${active} downloading` : ''}${pct !== undefined ? `, ${pct}%` : ''}${look ? ', needs a look' : ''}`
  const inner = useRef<HTMLSpanElement>(null)
  const width = useWidth(inner)
  const style = { width: width ?? undefined, '--dl-p': done ?? 0 } as CSSProperties
  return (
    <>
      <span className="dl-pill" data-material="control" data-state={active ? 'active' : 'idle'} data-needs={look || undefined} style={style}>
        <span ref={inner} className="dl-pill-in">
          <button type="button" className="icon-btn dl-btn" aria-label="Downloads" title={label} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(true)}>
            <span className="dl-ring" data-progress={done !== undefined || undefined} aria-hidden="true"><DownloadIcon /></span>
            {active > 0 && <span key="txt" className="dl-txt dl-fade" aria-hidden="true">{active}{pct !== undefined && <> · {pct}%</>}</span>}
            {look && <i className="dl-dot" aria-hidden="true" />}
          </button>
        </span>
      </span>
      {open && (
        <Drawer variant="bottom" title="Downloads" onClose={() => setOpen(false)} className="dl-sheet">
          {queueQ.isPending ? <p className="dl-note" role="status">Loading…</p>
            : items.length === 0 ? <p className="dl-note">Nothing is downloading.</p>
            : <ul className="dl-list" aria-label="Queue" data-material="panel">{items.map((e) => <QueueRow key={e.id} e={e} onRemove={() => removal.ask(e)} />)}</ul>}
          {held.length > 0 && (
            <>
              <h2 className="dl-head">Waiting</h2>
              <ul className="dl-list" aria-label="Waiting releases" data-material="panel">{held.map((h) => <HeldRow key={h.id} h={h} onRemove={() => heldRemoval.ask(h)} />)}</ul>
            </>
          )}
          <button type="button" className="dl-all" onClick={() => { setOpen(false); navigate(DOWNLOAD_PATH) }}><span>See all</span><ChevronIcon /></button>
          {removal.dialog}
          {heldRemoval.dialog}
        </Drawer>
      )}
    </>
  )
}
