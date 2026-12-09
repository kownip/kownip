import type { components } from '@kow/shared'

/** A dashboard answer typed against the spec, so a field the spec requires cannot be missing. */
const emptyDashboard: components['schemas']['Dashboard'] = {
  generated_at: '2026-01-01T00:00:00Z', unavailable: [], health: { status: 'ok' },
  server: { name: '', version: 'dev', spec_version: '0.6.0', uptime_s: 0, started_at: '2026-01-01T00:00:00Z' },
  libraries: [], library_counts: [], jobs: { running: 0, queued: 0, paused: 0, recent: [] }, activity: { dropped: 0, recent: [] },
}

/** What a fake moss answers when a test does not care about the data. A page draws what arrives, so an answer that is
    not a list (the dashboard, the job queue, the naming settings) has its own empty shape. */
export function emptyAnswer(url: string): unknown {
  if (url.includes('/api/v1/admin/dashboard')) {
    return emptyDashboard
  }
  if (url.includes('/api/v1/admin/queue')) return { lanes: [], pending: {}, running: 0 }
  if (url.includes('/api/v1/admin/naming')) return { tokens: { movie_file: [], movie_folder: [], episode_file: [], series_folder: [], season_folder: [] } }
  // A request list counts every match, past its limit.
  if (url.includes('/api/v1/requests')) return { items: [], total: 0 }
  return { items: [], dropped: 0 }
}
