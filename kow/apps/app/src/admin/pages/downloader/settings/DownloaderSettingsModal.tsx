import './Settings.css'
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { CastIcon, ConfirmDialog, DownloadIcon, Drawer, ErrorPanel, GlobeIcon, ServerIcon, SkeletonBar, SlidersIcon } from '@kow/shared'
import { useClients, type DownloadClient } from '../../../api/queries/downloadClients'
import { useDownloaderSettings, useDownloaderSnapshot } from '../../../api/queries/downloader'
import { FormSections, type FormSection } from '../../../components/ModalForm'
import '../../../components/AcquisitionForms.css'
import { DownloadsSection } from './DownloadsSection'
import { GeneralSection } from './GeneralSection'
import { SectionContext } from './SectionFooter'
import { ServersSection, usenetServers } from './ServersSection'
import { StreamingSection } from './StreamingSection'
import { TorrentSection } from './TorrentSection'
import type { SectionId } from './settingsLink'

const TITLES: Record<SectionId, string> = { general: 'General', servers: 'Servers', downloads: 'Downloads', streaming: 'Streaming', torrent: 'Torrent' }

/** The built-in torrent client the Torrent section edits: the first that is on, else the first. */
export const torrentClient = (clients: readonly DownloadClient[]) => {
  const own = clients.filter((c) => c.kind === 'torrent')
  return own.find((c) => c.enabled) ?? own[0]
}

/** The Downloader's settings: a centred dialog with a rail of its own. A section saves by itself, and a section that
    holds changes is kept while another shows. `section` and `server` come from the address (see `useSettingsLink`). */
export function DownloaderSettingsModal({ section, server, demand, onSection, onServer, onClose }: {
  section: SectionId
  server: string | null
  demand: boolean
  onSection: (section: SectionId) => void
  onServer: (id: string | null) => void
  onClose: () => void
}) {
  const clientsQ = useClients()
  const settingsQ = useDownloaderSettings()
  const snapshot = useDownloaderSnapshot()
  const [footer, setFooter] = useState<HTMLElement | null>(null)
  const [dirty, setDirty] = useState<Partial<Record<SectionId, boolean>>>({})
  const [asking, setAsking] = useState(false)

  const clients = useMemo(() => clientsQ.data?.items ?? [], [clientsQ.data])
  const torrent = torrentClient(clients)
  const servers = usenetServers(clients)
  const settings = settingsQ.data
  const usenet = snapshot.data?.usenet

  // The sections get this one function for good: a new one on each change of `dirty` would make each section report its
  // state again, and that changes `dirty`.
  const closing = useRef({ dirty, onClose })
  useEffect(() => { closing.current = { dirty, onClose } })
  const requestClose = useCallback(() => {
    if (Object.values(closing.current.dirty).some(Boolean)) setAsking(true)
    else closing.current.onClose()
  }, [])
  const reportFor = useCallback((id: SectionId) => (isDirty: boolean) => setDirty((now) => (now[id] === isDirty ? now : { ...now, [id]: isDirty })), [])

  const entries: { id: SectionId; icon: ReactNode; count?: number; content: ReactNode }[] = settings && !clientsQ.isPending ? [
    { id: 'general', icon: <SlidersIcon />, content: <GeneralSection settings={settings} usenet={usenet} /> },
    { id: 'servers', icon: <ServerIcon />, count: servers.length, content: <ServersSection clients={clients} usenet={usenet} server={server} demand={demand} onEdit={onServer} /> },
    { id: 'downloads', icon: <DownloadIcon />, content: <DownloadsSection settings={settings} /> },
    { id: 'streaming', icon: <CastIcon />, content: <StreamingSection settings={settings} server={servers[0]?.id} /> },
    // The torrent client is set up here too: it shows while there is one, and while the address asks for it.
    ...(torrent || section === 'torrent' ? [{ id: 'torrent' as const, icon: <GlobeIcon />, content: <TorrentSection client={torrent} demand={demand} /> }] : []),
  ] : []
  const sections: FormSection[] = entries.map((e) => ({
    id: panelId(e.id),
    title: TITLES[e.id],
    icon: e.icon,
    count: e.count,
    content: <SectionScope id={e.id} active={section === e.id} footer={footer} reportFor={reportFor} close={requestClose}>{e.content}</SectionScope>,
  }))

  const failed = (clientsQ.isError && !clientsQ.data) ? clientsQ : (settingsQ.isError && !settings) ? settingsQ : undefined

  return (
    <Drawer
      title="Downloader settings"
      description="How kownip downloads, checks and streams."
      variant="modal"
      className="acq-form-modal dlr-settings"
      onClose={requestClose}
      footer={<div ref={setFooter} className="dlr-set-footer" />}
    >
      {failed ? (
        <ErrorPanel error={failed.error} title="Couldn't load the settings" onRetry={() => void failed.refetch()} />
      ) : sections.length === 0 ? (
        <div aria-busy="true" aria-label="Loading the settings" className="dlr-set-loading"><SkeletonBar width={160} /><SkeletonBar width="80%" /><SkeletonBar width="60%" /></div>
      ) : (
        <FormSections label="Sections" sections={sections} value={panelId(section)} onChange={(id) => onSection(sectionOf(id))} />
      )}
      {asking && (
        <ConfirmDialog title="Discard your changes?" confirmLabel="Discard" tone="danger" onConfirm={onClose} onCancel={() => setAsking(false)}>
          Some settings were changed and are not saved. Closing drops them.
        </ConfirmDialog>
      )}
    </Drawer>
  )
}

/** The dialog's ids are the section's own with a prefix, so they stay apart from other ids on the page. */
const panelId = (id: SectionId) => `dlr-set-${id}`
const sectionOf = (id: string) => id.replace(/^dlr-set-/, '') as SectionId

function SectionScope({ id, active, footer, reportFor, close, children }: {
  id: SectionId
  active: boolean
  footer: HTMLElement | null
  reportFor: (id: SectionId) => (dirty: boolean) => void
  close: () => void
  children: ReactNode
}) {
  const setDirty = useMemo(() => reportFor(id), [reportFor, id])
  const value = useMemo(() => ({ active, footer, close, setDirty }), [active, footer, close, setDirty])
  return <SectionContext.Provider value={value}>{children}</SectionContext.Provider>
}
