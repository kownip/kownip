/* Hooks for the quality list, size limits and quality profiles. */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { api, type components } from '@kow/shared'
import { markOld } from '../../../changed'
import { titleAcquisitionKeys } from '../../../queries/downloads'
import { qualitiesQuery, qualityProfilesQuery } from '../../../queries/qualities'
import { useSaving } from '../useSaving'
import { acquisitionKeys } from './acquisitionKeys'

type S = components['schemas']
export type Quality = S['Quality']
export type SizeLimits = S['SizeLimits']
export type QualityProfileSize = S['QualityProfileSize']
export type QualityProfile = S['QualityProfile']
export type QualityProfileInput = S['QualityProfileInput']
export type QualityProfileItem = S['QualityProfileItem']
export type FormatScores = S['FormatScores']
export type ProfileUsage = S['ProfileUsage']
export type AcquisitionDefaults = S['AcquisitionDefaults']

const setQualityLimits = (key: string, body: SizeLimits) => api.put('/api/v1/admin/qualities/{key}', { path: { key }, body })
const setQualityTitle = (key: string, title: string) => api.put('/api/v1/admin/qualities/{key}/title', { path: { key }, body: { title } })
const resetQualityLimits = (key: string) => api.delete('/api/v1/admin/qualities/{key}', { path: { key } })
const saveQualityProfile = (body: QualityProfileInput, id?: string) =>
  id ? api.put('/api/v1/admin/quality-profiles/{id}', { path: { id }, body }) : api.post('/api/v1/admin/quality-profiles', { body })
const deleteQualityProfile = (id: string, replacement?: string) =>
  api.delete('/api/v1/admin/quality-profiles/{id}', { path: { id }, query: replacement ? { replacement } : {} })
const setLibraryProfile = (id: string, profile: string | null) =>
  profile
    ? api.put('/api/v1/admin/libraries/{id}/quality-profile', { path: { id }, body: { profile_id: profile } })
    : api.delete('/api/v1/admin/libraries/{id}/quality-profile', { path: { id } })

/** The quality list, under the key the quality names elsewhere read, so a change here renames them too. The portal is
    admin-only already, so unlike `useQualityList` this does not wait for the signed-in user. */
export function useQualities() {
  return useQuery(qualitiesQuery())
}

/** Save one quality's limits. The answer replaces that row in the cached list, so the table stays current. */
export function useSetQualityLimits() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ key, limits }: { key: string; limits: SizeLimits }) => setQualityLimits(key, limits),
    onSuccess: (quality) => {
      queryClient.setQueryData(qualitiesQuery().queryKey, (list) =>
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
      queryClient.setQueryData(qualitiesQuery().queryKey, (list) =>
        list && { items: list.items.map((q) => (q.key === quality.key ? quality : q)) })
    },
  })
}

export function useResetQualityLimits() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (key: string) => resetQualityLimits(key),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: qualitiesQuery().queryKey }),
  })
}

export function useQualityProfiles() {
  return useQuery(qualityProfilesQuery())
}

/** A library and the server name their default profile, a request offers the profiles, and a delete with a
    replacement moves titles to another profile. */
export function profilesChanged(queryClient: QueryClient) {
  markOld(queryClient, acquisitionKeys.libraryProfiles, ['request-options'], titleAcquisitionKeys.all)
  return Promise.all([
    queryClient.invalidateQueries({ queryKey: qualityProfilesQuery().queryKey }),
    // The first profile becomes the server's default, and the profiles page shows which one that is.
    queryClient.invalidateQueries({ queryKey: acquisitionKeys.defaults }),
  ])
}

/** Create a profile, or replace the one with `id`. */
export function useSaveQualityProfile() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, profile }: { id?: string; profile: QualityProfileInput }) => saveQualityProfile(profile, id),
    onSuccess: () => profilesChanged(queryClient),
  })
}

/** Delete a profile. While something uses it, moss needs `replacement`: that profile takes over every use. */
export function useDeleteQualityProfile() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, replacement }: { id: string; replacement?: string }) => deleteQualityProfile(id, replacement),
    onSuccess: () => profilesChanged(queryClient),
  })
}

/** What uses a profile: what a delete needs a replacement for. */
export const useProfileUsage = (id: string | undefined) =>
  useQuery({
    queryKey: ['quality-profile-usage', id],
    queryFn: () => api.get('/api/v1/admin/quality-profiles/{id}/usage', { path: { id: id ?? '' } }),
    enabled: !!id,
    staleTime: 0,
  })

/** The stored defaults: the server's default profile and the default library of each kind. */
export const useAcquisitionDefaults = () =>
  useQuery({ queryKey: acquisitionKeys.defaults, queryFn: () => api.get('/api/v1/admin/acquisition-defaults') })

export const useSetAcquisitionDefaults = () =>
  useSaving(
    (body: Partial<AcquisitionDefaults>) => api.put('/api/v1/admin/acquisition-defaults', { body }),
    [acquisitionKeys.defaults],
    (client) => markOld(client, ['request-options'], titleAcquisitionKeys.all),
  )

/** Every library's default quality profile (libraries with none are left out). */
export const useLibraryProfiles = () => useQuery({ queryKey: acquisitionKeys.libraryProfiles, queryFn: () => api.get('/api/v1/admin/library-profiles') })

export const useSetLibraryProfile = () =>
  useSaving(({ library, profile }: { library: string; profile: string | null }) => setLibraryProfile(library, profile), [acquisitionKeys.libraryProfiles], (client) => markOld(client, ['request-options']))
