import type { components } from '@kow/shared'

/** A dashboard answer typed against the spec, so a field the spec requires cannot be missing. */
const emptyDashboard: components['schemas']['Dashboard'] = {
  generated_at: '2026-01-01T00:00:00Z', unavailable: [], health: { status: 'ok' },
  server: { name: '', version: 'dev', spec_version: '0.6.0', uptime_s: 0, started_at: '2026-01-01T00:00:00Z' },
  libraries: [], library_counts: [], jobs: { running: 0, queued: 0, paused: 0, recent: [] }, activity: { dropped: 0, recent: [] },
}

const emptyQueue: components['schemas']['Queue'] = {
  work: [], lanes: [], pending: { idle: 0, background: 0, normal: 0, requested: 0 }, running: 0, running_tasks: [], next: [], finished: [],
}

/** What a fake moss answers when a test does not care about the data. A page draws what arrives, so an answer that is
    not a list (the dashboard, the job queue, the naming settings) has its own empty shape. */
export function emptyAnswer(url: string): unknown {
  if (url.includes('/api/v1/admin/dashboard')) {
    return emptyDashboard
  }
  // The dashboard's charts read the metrics history and the insights.
  if (url.includes('/api/v1/admin/metrics')) return { window_s: 60, step_s: 10, samples: [] }
  if (url.includes('/api/v1/admin/insights/')) {
    const range = { from: '2026-01-01T00:00:00Z', to: '2026-01-02T00:00:00Z', tz: 'UTC', bucket: 'day', history_since: null }
    if (url.includes('/insights/people')) return { range, summary: { active_users: 0, plays: 0, watch_ms: 0 }, users: [] }
    if (url.includes('/insights/titles')) return { range, sort: 'plays', movies: [], shows: [], libraries: [], unfinished: [] }
    if (url.includes('/insights/playback')) return { range, summary: { plays: 0, movie_plays: 0, episode_plays: 0, watch_ms: 0, completed: 0, peak_streams: 0, peak_at: null }, series: [], hours: Array(168).fill(0), peaks: [] }
    if (url.includes('/insights/bandwidth')) return { range, summary: { bytes: 0, daily_avg_bytes: 0, peak_bytes_per_s: 0, peak_day: null }, days: [], users: [] }
  }
  if (url.includes('/api/v1/admin/queue')) return emptyQueue
  if (url.includes('/api/v1/admin/naming')) return { tokens: { movie_file: [], movie_folder: [], episode_file: [], series_folder: [], season_folder: [] } }
  // A request list counts every match, past its limit.
  if (url.includes('/api/v1/requests')) return { items: [], total: 0 }
  return { items: [], dropped: 0 }
}
