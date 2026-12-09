import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { POLL, pollWhile, serverInfoKeys } from '@kow/shared'
import { getSettings, getTranscodeHardware, type TranscodeHardware, patchSettings } from './client'

/** The settings. No timer: they change only when an admin saves them, and each save refetches. */
export function useSettings() {
  return useQuery({ queryKey: ['settings'], queryFn: getSettings })
}

/** What vod's startup probe found. It keeps asking while the probe is still running (the report is empty). */
export function useTranscodeHardware(enabled = true, watching = false) {
  return useQuery({
    queryKey: ['transcode-hardware'],
    queryFn: getTranscodeHardware,
    enabled,
    refetchInterval: pollWhile<TranscodeHardware>((d) => watching || !!(d?.enabled && d.backends.length === 0), POLL.live, false),
  })
}

/** Change settings. moss answers with the whole list, which replaces the cache so every row is current. */
export function usePatchSettings() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: patchSettings,
    onSuccess: (settings, patch) => {
      // Most of what the server answers can depend on a setting, so each screen reads its answers again when it opens.
      void queryClient.invalidateQueries({ refetchType: 'none' })
      queryClient.setQueryData(['settings'], settings)
      // A hardware setting changes which encoder new streams get, and a new device is probed again.
      if (Object.keys(patch).some((k) => /^(KOWNIP_TRANSCODE_|MOSS_)HWACCEL/.test(k))) void queryClient.invalidateQueries({ queryKey: ['transcode-hardware'] })
      // The public URL and the sign-in settings change what moss offers on the sign-in page.
      if (['KOWNIP_SERVER_PUBLIC_URL', 'KOWNIP_ACCOUNTS_SIGNIN_METHODS', 'KOWNIP_SIGNIN_ARTWORK'].some((k) => k in patch)) void queryClient.invalidateQueries({ queryKey: serverInfoKeys.all })
    },
  })
}

