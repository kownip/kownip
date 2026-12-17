import './Downloader.css'
import '../AcquisitionDownloads.css'
import type { ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import { Chips, EmptyState, ErrorPanel, SettingsArea, SettingsIcon, SettingsTabs, SkeletonBar, Surface, useQueryTabs, usePhoneLayout, type SettingsTabItem } from '@kow/shared'
import { useBuiltinClientOn, useDownloaderSnapshot, type DownloaderSnapshot } from '../../api/queries/downloader'
import { Link } from '../../router'
import { ConnectionsTab } from './ConnectionsTab'
import { QueueTab } from './QueueTab'
import { StatusStrip } from './StatusStrip'
import { StatusTab } from './StatusTab'
import { TorrentTab } from './TorrentTab'
import { WarningsTab } from './WarningsTab'
import { DownloaderSettingsModal } from './settings/DownloaderSettingsModal'
import { useSettingsLink } from './settings/settingsLink'

type Part = 'queue' | 'connections' | 'warnings' | 'status'
const PARTS: Part[] = ['queue', 'connections', 'warnings', 'status']
const isPart = (value: string | null): value is Part => PARTS.some((p) => p === value)

/** The Usenet tabs, with a count of the warnings after Warnings while there are some. */
const usenetParts = (warnings: number): SettingsTabItem[] => [
  { id: 'queue', label: 'Queue' },
  { id: 'connections', label: 'Connections' },
  { id: 'warnings', label: 'Warnings', count: warnings },
  { id: 'status', label: 'Status' },
]

/** The Downloader page's body: kownip's own downloaders, live. With no built-in client it says so and points to Clients. */
export function DownloaderPanel() {
  const clients = useBuiltinClientOn()
  const snapshot = useDownloaderSnapshot(clients.on)
  const link = useSettingsLink()
  // The settings open from the address, also with no built-in client on: that is where the first server is added.
  const settings = link.section && (
    <DownloaderSettingsModal section={link.section} server={link.server} demand={link.demand} onSection={link.open} onServer={link.editServer} onClose={link.close} />
  )
  if (clients.pending) return <Loading />
  if (!clients.on) {
    return (
      <>
        <EmptyState
          className="acq-empty dlr-empty"
          fill={false}
          action={
            <>
              <button type="button" className="btn primary" onClick={() => link.open('servers')}>Add a server</button>
              <Link className="btn" to="/download/clients">Go to Clients</Link>
            </>
          }
        >
          No built-in download client is on. Add a server, or turn one on under Clients, and kownip&apos;s own downloader shows here.
        </EmptyState>
        {settings}
      </>
    )
  }
  if (snapshot.isError && !snapshot.data) {
    return <ErrorPanel error={snapshot.error} title="Couldn't load the downloader" onRetry={() => void snapshot.refetch()} />
  }
  if (!snapshot.data) return <Loading />
  return (
    <>
      {snapshot.isError && <p className="dlr-note" role="status">Can&apos;t reach the server. These are the last numbers it gave.</p>}
      <Engines
        data={snapshot.data}
        retry={() => void snapshot.refetch()}
        retrying={snapshot.isFetching}
        settingsButton={<button type="button" className="btn" onClick={() => link.open()}><SettingsIcon />Settings</button>}
      />
      {settings}
    </>
  )
}

/** The loading look: the strip's frame and a few rows, where the real ones will be. */
function Loading() {
  return (
    <div className="dlr-loading" aria-busy="true" aria-label="Loading the downloader">
      <Surface variant="panel" className="dlr-strip">
        <SkeletonBar width={96} />
        <SkeletonBar width={160} />
        <SkeletonBar width={120} />
        <SkeletonBar width={140} />
      </Surface>
      <SkeletonBar width="70%" />
      <SkeletonBar width="90%" />
      <SkeletonBar width="80%" />
    </div>
  )
}

/** The tabs of the engines that are on, and the open one. The tab and the part are in the address (`?engine=&part=`), the
    job a link names in `?job=`. A job that only the torrent downloader has opens that tab. */
function Engines({ data, retry, retrying, settingsButton }: { data: DownloaderSnapshot; retry: () => void; retrying: boolean; settingsButton: ReactNode }) {
  const { usenet, torrent } = data
  const job = useSearchParams()[0].get('job') ?? undefined
  const { tab, sub, onChange } = useQueryTabs('engine', 'part')
  const phone = usePhoneLayout()

  const inTorrent = !!job && !!torrent?.torrents.some((t) => t.id === job) && !usenet?.jobs.some((j) => j.id === job)
  const engine = usenet && torrent ? (tab === 'torrent' || tab === 'usenet' ? tab : inTorrent ? 'torrent' : 'usenet') : usenet ? 'usenet' : 'torrent'
  const part: Part = isPart(sub) ? sub : 'queue'
  const both = !!usenet && !!torrent
  // A tab panel of its own for each part, unless the wide strip has two levels (then the Usenet panel is the engine's).
  const ownPanel = !both || phone

  const body = (panel: string) => {
    if (panel === 'torrent' && torrent) {
      return <SettingsArea area="torrent" tab={both ? 'torrent' : undefined}>{() => <div className="dlr-part"><TorrentTab torrent={torrent} job={job} /></div>}</SettingsArea>
    }
    if (!usenet) return null
    return (
      <SettingsArea area={panel} tab={ownPanel ? panel : undefined}>
        {(area) => (
          <div className="dlr-part">
            {area === 'connections' ? <ConnectionsTab usenet={usenet} onRetry={retry} retrying={retrying} />
              : area === 'warnings' ? <WarningsTab usenet={usenet} />
              : area === 'status' ? <StatusTab usenet={usenet} />
              : <QueueTab usenet={usenet} job={job} />}
          </div>
        )}
      </SettingsArea>
    )
  }

  // The strip describes the whole downloader, so it stands over the tabs. Without a Usenet downloader the Settings button
  // stands alone.
  const strip = usenet
    ? <StatusStrip usenet={usenet} end={settingsButton} />
    : <div className="dlr-bar">{settingsButton}</div>

  // On a phone the page's own pages are already a row of chips that sticks under the top bar, so these rows scroll with the
  // page: a second sticky row would lie over the first.
  if (phone && usenet) {
    return (
      <div className="dlr-phone">
        {strip}
        {torrent && (
          <Chips
            label="Downloaders"
            tabs={[{ id: 'usenet', label: 'Usenet' }, { id: 'torrent', label: 'Torrent' }]}
            value={engine}
            onChange={(next) => onChange(next, next === 'usenet' ? part : undefined)}
          />
        )}
        {engine === 'usenet' && <Chips label="Downloader pages" tabs={usenetParts(usenet.warnings.length)} value={part} onChange={(next) => onChange('usenet', next)} />}
        {body(engine === 'torrent' ? 'torrent' : part)}
      </div>
    )
  }
  if (usenet && torrent) {
    return (
      <>
        {strip}
        <SettingsTabs
          label="Downloaders"
          tabs={[{ id: 'usenet', label: 'Usenet', sub: usenetParts(usenet.warnings.length) }, { id: 'torrent', label: 'Torrent' }]}
          tab={engine}
          sub={engine === 'usenet' ? part : undefined}
          onChange={(next, nextSub) => onChange(next, next === 'usenet' ? nextSub ?? 'queue' : undefined)}
        >
          {body}
        </SettingsTabs>
      </>
    )
  }
  if (usenet) {
    return (
      <>
        {strip}
        <SettingsTabs label="Downloader pages" tabs={usenetParts(usenet.warnings.length)} tab={part} onChange={(next) => onChange('usenet', next)}>
          {body}
        </SettingsTabs>
      </>
    )
  }
  return (
    <>
      {strip}
      {body('torrent')}
    </>
  )
}
