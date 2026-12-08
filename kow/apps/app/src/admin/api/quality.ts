/* Hooks for the quality list, size limits and quality profiles. */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import {
  createQualityProfile, deleteQualityProfile, listQualities, listQualityProfiles, replaceQualityProfile,
  resetQualityLimits, setQualityLimits, setQualityTitle,
  type Quality, type QualityProfileInput, type SizeLimits,
} from './client'
import { markOld } from '../../changed'
import { QUALITIES_KEY } from '../../title/qualityNames'

const QUALITIES = QUALITIES_KEY
const PROFILES = ['quality-profiles']

/** The quality list, under the key the quality names elsewhere read, so a change here renames them too. The portal is
    admin-only already, so unlike `useQualityList` this does not wait for the signed-in user. */
export function useQualities() {
  return useQuery({ queryKey: QUALITIES, queryFn: listQualities })
}

/** Save one quality's limits. The answer replaces that row in the cached list, so the table stays current. */
export function useSetQualityLimits() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ key, limits }: { key: string; limits: SizeLimits }) => setQualityLimits(key, limits),
    onSuccess: (quality) => {
      queryClient.setQueryData<{ items: Quality[] }>(QUALITIES, (list) =>
        list && { items: list.items.map((q) => (q.key === quality.key ? quality : q)) })
    },
  })
}

/** Save one quality's title. An empty title, or the quality's own name, clears it. */
export function useSetQualityTitle() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ key, title }: { key: string; title: string }) => setQualityTitle(key, title),
    onSuccess: (quality) => {
      queryClient.setQueryData<{ items: Quality[] }>(QUALITIES, (list) =>
        list && { items: list.items.map((q) => (q.key === quality.key ? quality : q)) })
    },
  })
}

export function useResetQualityLimits() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (key: string) => resetQualityLimits(key),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: QUALITIES }),
  })
}

export function useQualityProfiles() {
  return useQuery({ queryKey: PROFILES, queryFn: listQualityProfiles })
}

/** A library names its default profile, and a request offers the profiles. */
function profilesChanged(queryClient: QueryClient) {
  markOld(queryClient, ['library-profiles'], ['request-options'])
  return queryClient.invalidateQueries({ queryKey: PROFILES })
}

/** Create a profile, or replace the one with `id`. */
export function useSaveQualityProfile() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, profile }: { id?: string; profile: QualityProfileInput }) =>
      id ? replaceQualityProfile(id, profile) : createQualityProfile(profile),
    onSuccess: () => profilesChanged(queryClient),
  })
}

export function useDeleteQualityProfile() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => deleteQualityProfile(id),
    onSuccess: () => profilesChanged(queryClient),
  })
}
