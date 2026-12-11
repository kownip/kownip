// Quality display names. Grabs, releases and history carry only the quality key (`webdl-1080p`); moss's quality list
// holds the name to show (`WEBDL-1080p`, spelled as Sonarr spells it). One cached list serves every screen.
import { useCallback, useMemo } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useAuth } from '@kow/shared'
import { qualitiesQuery } from '../queries/qualities'

/** The quality list. It is an admin read, so it loads only for an admin. */
export function useQualityList() {
  const { state: auth } = useAuth()
  const admin = auth.status === 'signedIn' && auth.user.is_admin
  return useQuery({ ...qualitiesQuery(), staleTime: 60_000, enabled: admin })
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

/** A function from a quality key to its place in moss's list, which is worst first. A key the list does not hold, or a
    list that has not loaded, is null (it sorts last). */
export function useQualityRank(): (key: string) => number | null {
  const items = useQualityList().data?.items
  const ranks = useMemo(() => items && new Map(items.map((q, at) => [q.key, at])), [items])
  return useCallback((key) => ranks?.get(key) ?? null, [ranks])
}
