import { expect, test } from 'vitest'
import { areaOf, dotKeyOf, draftOf, isAdvanced, parseDraft, settingsKey, settingLabel } from './settingsModel'

/* moss renamed its settings (`MOSS_TASK_WORKERS` is now `KOWNIP_JOBS_WORKERS`); both spellings must land in the same
   place with the same label, or a tab comes up empty. */
test.each([
  ['MOSS_LIBRARY_SCAN_INTERVAL', 'defaults'],
  ['KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE', 'defaults'],
  ['MOSS_METADATA_LANGUAGE', 'metadata'],
  ['KOWNIP_METADATA_LANGUAGE', 'metadata'],
  ['KOWNIP_METADATA_PROVIDER', 'metadata'],
  ['KOWNIP_METADATA_TMDB_API_KEY', 'metadata'],
  ['KOWNIP_SEARCH_ONLINE_FOR_USERS', 'metadata'],
  ['KOWNIP_METADATA_TMDB_RATE', 'tasks'],
  ['KOWNIP_JOBS_WORKERS', 'tasks'],
  ['KOWNIP_JOBS_KEEP', 'tasks'],
  ['KOWNIP_PLAYBACK_RESUME_MIN_PERCENT', 'playback'],
  ['KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE', 'playback'],
  ['KOWNIP_ACCOUNTS_SESSION_TTL', 'playback'],
  ['KOWNIP_TRANSCODE_MAX_STREAMS', 'playback'],
  ['KOWNIP_TRANSCODE_HWACCEL', 'transcoding'],
  ['KOWNIP_TRANSCODE_FFMPEG_PATH', 'transcoding'],
  ['KOWNIP_SERVER_HTTP_ADDR', 'general'],
  ['KOWNIP_SERVER_NAME', 'general'],
  ['KOWNIP_ACCOUNTS_COOKIE_SECURE', 'general'],
  ['KOWNIP_METRICS_TOKEN', 'general'],
  ['KOWNIP_SERVER_PUBLIC_URL', 'signin'],
  ['KOWNIP_ACCOUNTS_SIGNIN_METHODS', 'signin'],
  ['KOWNIP_SIGNIN_ARTWORK', 'signin'],
  ['KOWNIP_EXPORT_STRM_ENABLED', 'strm'],
  ['KOWNIP_EXPORT_STRM_KEY', 'strm'],
  ['KOWNIP_EXPORT_WEBDAV_ENABLED', 'webdav'],
  ['KOWNIP_EXPORT_NFS_ENABLED', 'mount'],
  ['KOWNIP_EXPORT_NFS_PORT', 'mount'],
  ['KOWNIP_EXPORT_MOUNT_KEY', 'mount'],
  ['KOWNIP_EXPORT_MOUNT_PATH', 'mount'],
])('%s is shown under %s', (key, area) => {
  expect(areaOf({ key })).toBe(area)
})

test('the current and old keys use the current label', () => {
  expect(settingsKey('KOWNIP_JOBS_WORKERS')).toBe('KOWNIP_JOBS_WORKERS')
  expect(settingsKey('MOSS_TASK_WORKERS')).toBe('KOWNIP_JOBS_WORKERS')
  expect(settingLabel('MOSS_TASK_WORKERS')).toBe('Background Workers')
  expect(settingLabel('KOWNIP_JOBS_WORKERS')).toBe('Background Workers')
  expect(settingLabel('KOWNIP_SERVER_TLS')).toBe('HTTPS')
  expect(settingLabel('KOWNIP_SERVER_TLS_KEY')).toBe('Private Key File')
  expect(settingLabel('KOWNIP_TRANSCODE_HWACCEL')).toBe('Hardware Encoder')
  expect(settingLabel('KOWNIP_METADATA_TMDB_RATE')).toBe('TMDB Requests per Second')
  expect(settingLabel('KOWNIP_ACCOUNTS_SIGNIN_METHODS')).toBe('Sign-in Methods')
  expect(settingLabel('KOWNIP_SIGNIN_ARTWORK')).toBe('Sign-in Artwork')
})

test('without a flag from moss, the basic keys are the same under either spelling', () => {
  expect(isAdvanced({ key: 'KOWNIP_METADATA_TMDB_API_KEY' })).toBe(false)
  expect(isAdvanced({ key: 'KOWNIP_TRANSCODE_WORK_DIR' })).toBe(false)
  expect(isAdvanced({ key: 'KOWNIP_JOBS_WORKERS' })).toBe(true)
  expect(isAdvanced({ key: 'KOWNIP_JOBS_WORKERS', advanced: false })).toBe(false)
})

test('a key is shown as its dotted registry name, under either spelling', () => {
  expect(dotKeyOf('KOWNIP_PLAYBACK_LINK_TTL')).toBe('admin.settings.playback.link_ttl')
  expect(dotKeyOf('MOSS_TASK_WORKERS')).toBe('admin.settings.jobs.workers')
  expect(dotKeyOf('KOWNIP_METADATA_TMDB_API_KEY')).toBe('admin.settings.metadata.tmdb_api_key')
})

const cache = (value: number, minimum = 1) =>
  ({ key: 'KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES', type: 'integer', value, minimum, source: 'default', writable: true, restart_required: false, description: '' }) as Parameters<typeof draftOf>[0]

test.each([
  [1073741824, '1G'],
  [1610612736, '1536M'],
  [1000000001, '1000000001B'],
  [0, '0'],
])('a setting of %d bytes is shown as %s, which reads back to the same number', (bytes, text) => {
  const setting = cache(bytes, 0)
  expect(draftOf(setting)).toBe(text)
  expect(parseDraft(setting, text)).toEqual({ ok: true, value: bytes })
})

test.each([
  ['512M', 512 * 1024 ** 2],
  ['2g', 2 * 1024 ** 3],
  ['1.5 GB', 1.5 * 1024 ** 3],
  ['256MiB', 256 * 1024 ** 2],
])('a size typed as %s is read', (text, bytes) => {
  expect(parseDraft(cache(0), text)).toEqual({ ok: true, value: bytes })
})

test.each(['512', 'lots', '', '-1G', '0', '0G', '99999999T'])('a size typed as "%s" is refused', (text) => {
  expect(parseDraft(cache(1), text).ok).toBe(false)
})
