// Quality display names. Grabs, releases and history carry only the quality key (`webdl-1080p`); moss's quality list
// holds the name to show (`WEBDL-1080p`, spelled as Sonarr spells it). One cached list serves every screen.
import { useCallback } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useAuth } from '@kow/shared'
import { loadQualities } from './titleAdmin'

export const QUALITIES_KEY = ['qualities'] as const

/** The quality list. It is an admin read, so it loads only for an admin. */
export function useQualityList() {
  const { state: auth } = useAuth()
  const admin = auth.status === 'signedIn' && auth.user.is_admin
  return useQuery({ queryKey: QUALITIES_KEY, queryFn: loadQualities, retry: false, staleTime: 60_000, enabled: admin })
}

/** A function from a quality key to its display name. It returns the key while the list loads, and for a user who is not an admin. */
export function useQualityName(): (key: string | null | undefined) => string {
  const list = useQualityList()
  const items = list.data?.items
  return useCallback((key) => {
    if (!key) return ''
    return items?.find((q) => q.key === key)?.name ?? key
  }, [items])
}
