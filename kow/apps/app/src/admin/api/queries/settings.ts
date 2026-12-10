import { queryOptions, useQueryClient, useQuery } from '@tanstack/react-query'
import { api, POLL, pollWhile, serverInfoKeys, type ApiAnswer, type components } from '@kow/shared'
import { useRefreshInterval } from '../../prefs'
import { useGuardedMutation } from '../recentSignIn'

/* The server settings, the schedule check and the transcoding hardware. */

export type ServerSetting = components['schemas']['ConfigSetting']
export type SettingValue = NonNullable<ServerSetting['value']>
/** Keys to change; `null` resets a key to its environment value or default. */
export type SettingsPatch = components['schemas']['ConfigPatch']
const patchSettings = (body: SettingsPatch) => api.patch('/api/v1/admin/config', { body })
const settingsQuery = () => queryOptions({ queryKey: ['settings'], queryFn: () => api.get('/api/v1/admin/config') })

export type TranscodeHardware = components['schemas']['TranscodeHardware']
export type TranscodeBackend = components['schemas']['TranscodeBackend']
const hardwareQuery = () => queryOptions({ queryKey: ['transcode-hardware'], queryFn: () => api.get('/api/v1/admin/transcode/hardware') })

/** What the running server does with HTTPS, and the certificate it uses. */
export type ServerTls = components['schemas']['ServerTls']
const serverTlsQuery = () => queryOptions({ queryKey: ['server-tls'], queryFn: () => api.get('/api/v1/admin/server/tls') })

/** Files and bytes the stored pictures use, by kind (`still` is an episode still). */
export type ImageUsage = components['schemas']['ImageUsage']
const imageUsageQuery = () => queryOptions({ queryKey: ['image-usage'], queryFn: () => api.get('/api/v1/admin/images/usage') })

/** What moss says about a valid schedule: the stored text, its kind, the time zone and the next runs. */
export type ScheduleCheck = ApiAnswer<'post', '/api/v1/admin/schedules/check'>
/** Check a schedule text without storing it. A bad text is a 400 whose message says what is wrong. */
export const checkSchedule = (schedule: string, allowManual: boolean) =>
  api.post('/api/v1/admin/schedules/check', { body: { schedule, allow_manual: allowManual } })

/** The settings. No timer: they change only when an admin saves them, and each save refetches. */
export function useSettings() {
  return useQuery(settingsQuery())
}

/** The HTTPS status. kownip reads the certificate files again every minute, so the answer is read again at the refresh interval. */
export function useServerTls() {
  const refresh = useRefreshInterval()
  return useQuery({ ...serverTlsQuery(), refetchInterval: refresh })
}

/** The space stored pictures use. It changes with a scan or a prune, so it is read when the page opens. */
export function useImageUsage() {
  return useQuery(imageUsageQuery())
}

/** What vod's startup probe found. It keeps asking while the probe is still running (the report is empty). */
export function useTranscodeHardware(enabled = true, watching = false) {
  return useQuery({
    ...hardwareQuery(),
    enabled,
    refetchInterval: pollWhile<TranscodeHardware>((d) => watching || !!(d?.enabled && d.backends.length === 0), POLL.live, false),
  })
}

/** Change settings. moss answers with the whole list, which replaces the cache so every row is current. A setting that
    controls access needs a recent sign-in: the save asks "Confirm it's you". */
export function usePatchSettings() {
  const queryClient = useQueryClient()
  return useGuardedMutation({
    mutationFn: patchSettings,
    onSuccess: (settings, patch) => {
      // Most of what the server answers can depend on a setting, so each screen reads its answers again when it opens.
      void queryClient.invalidateQueries({ refetchType: 'none' })
      queryClient.setQueryData(settingsQuery().queryKey, settings)
      // The stills settings decide which pictures are kept, so the usage line is read again.
      if (Object.keys(patch).some((k) => k.startsWith('KOWNIP_METADATA_STILLS'))) void queryClient.invalidateQueries({ queryKey: imageUsageQuery().queryKey })
      // A hardware setting changes which encoder new streams get, and a new device is probed again.
      if (Object.keys(patch).some((k) => /^(KOWNIP_TRANSCODE_|MOSS_)HWACCEL/.test(k))) void queryClient.invalidateQueries({ queryKey: hardwareQuery().queryKey })
      // The name shows in Libraries; the public URL and the sign-in settings change what moss offers on the sign-in page.
      // A reset sends null for the key, so `in` covers a reset too.
      if (['KOWNIP_SERVER_NAME', 'KOWNIP_SERVER_PUBLIC_URL', 'KOWNIP_ACCOUNTS_SIGNIN_METHODS', 'KOWNIP_SIGNIN_ARTWORK'].some((k) => k in patch)) void queryClient.invalidateQueries({ queryKey: serverInfoKeys.all })
    },
  })
}
