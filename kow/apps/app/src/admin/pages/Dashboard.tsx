import { useQueryClient } from '@tanstack/react-query'
import { PageHeader, RefreshIcon, ScanIcon, SkeletonBar, Surface, useNow } from '@kow/shared'
import { insightsKeys } from '../api/queries/insights'
import { useDashboard, type Dashboard as DashboardData } from '../api/queries/jobs'
import { metricsKeys } from '../api/queries/metrics'
import { useScanAllLibraries } from '../api/queries/libraries'
import { pageLead } from '../components/PageLead'
import { EgressWidget, PlaybackWidget, TopPeopleWidget, TopTitlesWidget } from './dashboard/Charts'
import { PinnedWidgets } from './dashboard/Pinned'
import { LibrariesWidget, NowPlaying, RecentActivityWidget, UsersWidget } from './dashboard/Lists'
import { ago, attentionOf, describeError, when } from './dashboard/model'
import { AttentionBand, HealthStrip, StatTiles } from './dashboard/Widget'
import './insights/Insights.css'
import './pages.css'
import './Dashboard.css'

/** The shape of the page while the first response is on its way: the figures, the strip and the widgets, in flat bars. */
function Skeleton() {
  return (
    <div className="dash-grid" role="status" aria-label="Loading the dashboard" aria-busy="true">
      <div className="dash-stats" aria-hidden="true">
        {Array.from({ length: 6 }, (_, t) => <SkeletonBar key={t} className="ins-sk-tile" />)}
      </div>
      <SkeletonBar className="ins-sk-tile" />
      {Array.from({ length: 4 }, (_, i) => (
        <Surface key={i} as="div" variant="panel" className="dash-w" data-size="half" aria-hidden="true">
          <SkeletonBar className="ins-sk-title" />
          <SkeletonBar className="ins-sk-chart" />
        </Surface>
      ))}
    </div>
  )
}

/** The dashboard's widgets, in the order and at the widths of the Silo media server's default dashboard: six figures, the
    health strip, what is playing, then the charts and lists on a 12-column grid (see Dashboard.css). */
function Body({ data }: { data: DashboardData }) {
  const attention = attentionOf(data, data.libraries)
  return (
    <>
      <AttentionBand items={attention} />
      <div className="dash-grid">
        <StatTiles data={data} />
        <HealthStrip data={data} attention={attention} />
        <NowPlaying streams={data.streams} />
        <PlaybackWidget />
        <EgressWidget />
        <TopTitlesWidget />
        <TopPeopleWidget />
        <LibrariesWidget data={data} />
        <UsersWidget />
        <RecentActivityWidget data={data} />
        <PinnedWidgets />
      </div>
    </>
  )
}

export function Dashboard() {
  const query = useDashboard()
  const { data, isPending, error } = query
  const client = useQueryClient()
  const scanAll = useScanAllLibraries()
  const now = useNow()
  const libraries = data?.libraries ?? []
  // Refresh reads everything on the page again: the dashboard, the metrics history and the insights of the widgets.
  const refresh = () => {
    void query.refetch()
    void client.invalidateQueries({ queryKey: metricsKeys.all })
    void client.invalidateQueries({ queryKey: insightsKeys.all })
  }
  return (
    <div className="page-head dash-page">
      <PageHeader
        title="Dashboard"
        {...pageLead('dashboard')}
        actions={
          <div className="kow-page-actions dash-actions">
            {data && (
              <time className="dash-muted dash-updated" dateTime={data.generated_at} title={when(data.generated_at)}>
                Updated {ago(data.generated_at, now)}
              </time>
            )}
            <button type="button" className="btn" onClick={refresh} disabled={query.isFetching} aria-busy={query.isFetching}>
              <RefreshIcon />{query.isFetching && !isPending ? 'Refreshing…' : 'Refresh'}
            </button>
            <button
              type="button"
              className="btn primary"
              onClick={() => scanAll.mutate(libraries.map((l) => l.id))}
              disabled={scanAll.isPending || libraries.length === 0}
            >
              <ScanIcon />Scan all libraries
            </button>
          </div>
        }
      />
      {isPending ? (
        <Skeleton />
      ) : error ? (
        <p role="alert" className="panel-error">
          Could not load the dashboard: {describeError(error)}
        </p>
      ) : (
        <Body data={data} />
      )}
    </div>
  )
}
