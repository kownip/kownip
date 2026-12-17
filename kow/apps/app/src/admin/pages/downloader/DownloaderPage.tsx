import './Downloader.css'
import '../AcquisitionDownloads.css'
import type { ReactNode } from 'react'
import { useParams, useSearchParams } from 'react-router'
import { BackIcon, EmptyState, ErrorPanel, SettingsArea, SettingsIcon, SettingsTabs, SkeletonBar, Surface, useQueryTabs, type SettingsTabItem } from '@kow/shared'
import { useClients } from '../../api/queries/downloadClients'
import { isDownloader, useDownloaderLive, type Downloader, type DownloaderLive, type UsenetSnapshot } from '../../api/queries/downloader'
import { CLIENTS_PATH } from '../../components/navItems'
import { Link, Navigate } from '../../router'
import { AccountsTab } from './AccountsTab'
import { CacheTab } from './CacheTab'
import { PART_LABELS, flavourOf, kindBesideName, type Part } from './flavours'
import { Part as SummaryPart, Summary } from '../acquisition/DownloadCells'
import { count, isActive } from './downloaderModel'
import { QueueTab } from './QueueTab'
import { StatusStrip } from './StatusStrip'
import { TorrentStatusTab, UsenetStatusTab } from './StatusTab'
import { TorrentTab } from './TorrentTab'
import { WarningsTab } from './WarningsTab'
import { DownloaderSettingsModal } from './settings/DownloaderSettingsModal'
import { useSettingsLink } from './settings/settingsLink'

/** The page of one of kownip's own downloaders (`/download/clients/<id>`): a way back to Clients, its name and kind,
    the status strip with its Settings button, and the tabs its kind and mode have. An external client has no page: its
    address goes to Clients, where its dialog opens. */
export function DownloaderPage() {
  const id = useParams().id ?? ''
  const clientsQ = useClients()
  const found = clientsQ.data?.items.find((c) => c.id === id)
  const client = found && isDownloader(found) ? found : undefined
  const live = useDownloaderLive(client?.id)

  if (clientsQ.isPending) return <Frame><Loading /></Frame>
  if (clientsQ.isError && !clientsQ.data) {
    return <Frame><ErrorPanel error={clientsQ.error} title="Couldn't load the download clients" onRetry={() => void clientsQ.refetch()} /></Frame>
  }
  if (found && !client) return <Navigate to={CLIENTS_PATH} replace />
  if (!client) {
    return (
      <Frame>
        <EmptyState className="acq-empty dlr-empty" fill={false} action={<Link className="btn" to={CLIENTS_PATH}>Go to Clients</Link>}>
          This downloader is gone. It was deleted, or the link is wrong.
        </EmptyState>
      </Frame>
    )
  }
  return (
    <Frame client={client}>
      {live.isError && !live.data ? (
        <ErrorPanel error={live.error} title="Couldn't load the downloader" onRetry={() => void live.refetch()} />
      ) : !live.data ? (
        <Loading />
      ) : (
        <Body client={client} live={live.data} stale={live.isError} retry={() => void live.refetch()} retrying={live.isFetching} />
      )}
    </Frame>
  )
}

/** The line over an on-demand downloader's checks: what is playing and what is being checked. The snapshot counts
    the streams but does not list them. */
function StreamsSummary({ usenet: u }: { usenet: UsenetSnapshot }) {
  const checking = u.jobs.filter(isActive).length
  return (
    <Summary>
      {u.activity.streams > 0 ? <SummaryPart n={count(u.activity.streams)}> playing</SummaryPart> : 'Nothing playing'}
      {checking > 0 && <SummaryPart n={count(checking)}> being checked</SummaryPart>}
    </Summary>
  )
}

/** Under the name: the kind when the name does not already say it, and Off while the downloader is off. */
function KindLine({ client }: { client: Downloader }) {
  const text = [kindBesideName(client), client.enabled ? undefined : 'Off'].filter(Boolean).join(' · ')
  return text ? <p className="dlr-kind">{text}</p> : null
}

/** The page's frame: the crumb back to Clients, and the name and kind once the downloader is known. */
function Frame({ client, children }: { client?: Downloader; children: ReactNode }) {
  return (
    <div className="list-page acquisition-page dlr-page">
      <div className="kow-page-title">
        <div className="title-stack">
          <Link className="crumb" to={CLIENTS_PATH}><BackIcon />Clients</Link>
          <h1>{client?.name ?? 'Downloader'}</h1>
          {client && <KindLine client={client} />}
        </div>
      </div>
      {children}
    </div>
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
      </Surface>
      <SkeletonBar width="70%" />
      <SkeletonBar width="90%" />
    </div>
  )
}

/** The strip, the tabs and the open one, and the settings dialog. The tab is in the address (`?part=`), the job a link
    names in `?job=` (it opens the tab that lists jobs). */
function Body({ client, live, stale, retry, retrying }: { client: Downloader; live: DownloaderLive; stale: boolean; retry: () => void; retrying: boolean }) {
  const job = useSearchParams()[0].get('job') ?? undefined
  const { tab, onChange } = useQueryTabs('part')
  const link = useSettingsLink()
  const parts = flavourOf(client).parts
  const part: Part = parts.find((p) => p === tab) ?? parts[0]!
  const warnings = live.kind === 'usenet' ? live.warnings.length : 0
  const tabs: SettingsTabItem[] = parts.map((id) => ({ id, label: PART_LABELS[id], ...(id === 'warnings' ? { count: warnings } : {}) }))
  const accounts = live.kind === 'usenet' ? live.accounts : []

  const body = (panel: string) => {
    if (live.kind === 'torrent') {
      return panel === 'status' ? <TorrentStatusTab torrent={live} /> : <TorrentTab torrent={live} job={job} />
    }
    switch (panel as Part) {
      case 'streams':
        return (
          <>
            <StreamsSummary usenet={live} />
            <QueueTab usenet={live} job={job} label="Checks"
              empty="Nothing is being checked. A release that kownip grabs is checked here before its files are added to the library." />
          </>
        )
      case 'cache': return <CacheTab client={client} usenet={live} onSettings={() => link.open('streaming')} />
      case 'accounts': return <AccountsTab usenet={live} onRetry={retry} retrying={retrying} onEdit={(id) => link.editAccount(id)} />
      case 'warnings': return <WarningsTab usenet={live} />
      case 'status': return <UsenetStatusTab usenet={live} />
      default: return <QueueTab usenet={live} job={job} />
    }
  }

  return (
    <>
      {stale && <p className="dlr-note" role="status">Can&apos;t reach the server. These are the last numbers it gave.</p>}
      <StatusStrip client={client} live={live} end={<button type="button" className="btn" onClick={() => link.open()}><SettingsIcon />Settings</button>} />
      <SettingsTabs label="Downloader pages" tabs={tabs} tab={part} onChange={(next) => onChange(next)}>
        {(panel) => <SettingsArea area={panel} tab={panel}>{(area) => <div className="dlr-part">{body(area)}</div>}</SettingsArea>}
      </SettingsTabs>
      {link.section && (
        <DownloaderSettingsModal client={client} live={accounts} section={link.section} account={link.account}
          onSection={link.open} onAccount={link.editAccount} onClose={link.close} />
      )}
    </>
  )
}
