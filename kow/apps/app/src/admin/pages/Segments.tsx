// The Segments page: find a series, movie or episode and open its segments, and the series with a rule of their own.
// What detection reads per library and when it runs are in the settings view (SegmentsSettings in Settings.tsx).
import { useEffect, useState } from 'react'
import { useQueries } from '@tanstack/react-query'
import { PageHeader, Panel, TextInput } from '@kow/shared'
import { useSegmentScope, useSegmentTitleSearch, seriesInfoQuery } from '../api/queries/segments'
import { PAGE_LEADS } from '../components/PageLead'
import { SectionGear } from '../components/SectionNav'
import { SettingsToggle } from '../components/SettingsToggle'
import { SEGMENTS_PATH, SEGMENTS_SETTINGS } from '../components/navItems'
import { Link } from '../router'
import { RULE_LABEL, itemPath, ruleOf, seriesPath } from './segmentsModel'
import { DetectionOffNote, useDetectionOn } from './SegmentsParts'
import '../components/ListPage.css'
import './Segments.css'

export function Segments() {
  const on = useDetectionOn()
  const lead = PAGE_LEADS.segments
  const toggle = <SettingsToggle open={false} page={SEGMENTS_PATH} settings={SEGMENTS_SETTINGS} title="Segments settings" />
  return (
    <div className="list-page page-head seg-page">
      <PageHeader title="Segments" lead={lead.description} summary={lead.summary} actions={toggle} phoneActions={<SectionGear page={SEGMENTS_PATH} />} />
      {on === false && <DetectionOffNote />}
      <Panel title="Open a title" className="seg-panel">
        <TitleSearch />
      </Panel>
      <Panel title="Series with their own rule" className="seg-panel">
        <SeriesRules />
      </Panel>
    </div>
  )
}

/** Find a series, a movie or an episode by name, and open its segments. */
function TitleSearch() {
  const [q, setQ] = useState('')
  const [debounced, setDebounced] = useState('')
  useEffect(() => {
    const t = window.setTimeout(() => setDebounced(q.trim()), 180)
    return () => window.clearTimeout(t)
  }, [q])
  const res = useSegmentTitleSearch(debounced)
  const hits = (res.data?.items ?? []).filter((h) => h.kind === 'series' || h.kind === 'movie' || h.kind === 'episode')
  return (
    <div className="seg-search">
      <TextInput type="search" aria-label="Series, movie or episode" placeholder="Series, movie or episode" value={q} onChange={(e) => setQ(e.target.value)} />
      {debounced !== '' && (
        res.isError ? <p className="drawer-note" role="alert">Search is not available.</p>
          : hits.length === 0 ? <p className="drawer-note" role="status">{res.isFetching ? 'Searching…' : 'No series, movie or episode has that name.'}</p>
            : (
              <ul className="seg-hits" aria-label="Titles">
                {hits.map((h) => (
                  <li key={`${h.kind}:${h.id}`}>
                    <Link to={h.kind === 'series' ? seriesPath(h.id) : itemPath(h.id, h.kind === 'episode' && h.parent ? `${h.parent.title}: ${h.title}` : h.title)}>
                      <b>{h.title}</b>
                      <span>{h.subtitle}</span>
                    </Link>
                  </li>
                ))}
              </ul>
            )
      )}
    </div>
  )
}

/** The series whose rule differs from their library's. The rule changes on the series' page. */
function SeriesRules() {
  const scope = useSegmentScope()
  const series = scope.data?.series ?? []
  const infos = useQueries({ queries: series.map((s) => seriesInfoQuery(s.series_id)) })
  if (scope.isError) return <p className="drawer-note" role="alert">Couldn't load the series rules.</p>
  if (!scope.data) return <p className="drawer-note" role="status">Loading…</p>
  if (series.length === 0) return <p className="drawer-note">No series has a rule of its own. Open a series to set one.</p>
  return (
    <ul className="seg-hits" aria-label="Series rules">
      {series.map((s, i) => (
        <li key={s.series_id}>
          <Link to={seriesPath(s.series_id)}>
            <b>{infos[i]?.data?.title ?? 'Series'}</b>
            <span>{RULE_LABEL[ruleOf(s.include)]}</span>
          </Link>
        </li>
      ))}
    </ul>
  )
}
