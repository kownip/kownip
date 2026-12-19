/* Hooks for the files of custom formats, quality profiles and quality definitions: export, read and import. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, type ApiBody, type components } from '@kow/shared'
import { qualitiesQuery } from '../../../queries/qualities'
import { profilesChanged } from './qualities'

type S = components['schemas']
export type RuleFileKind = S['RuleFileKind']
export type RuleFileReading = S['RuleFileReading']
export type RuleFileFormat = S['RuleFileFormat']
export type RuleFileProfile = S['RuleFileProfile']
export type RuleFileQuality = S['RuleFileQuality']
export type RuleFileNote = S['RuleFileNote']
export type RuleImportInput = S['RuleImportInput']
export type RuleFileApp = 'sonarr' | 'radarr'

/** The file of everything of `kind`, or of the items with these ids. It is read again each time it is shown. */
export function useRuleFile(kind: RuleFileKind, ids?: string[]) {
  return useQuery({
    queryKey: ['rule-file', kind, ids ?? 'all'],
    queryFn: () => api.get('/api/v1/admin/rule-files/{kind}', { path: { kind }, query: ids ? { ids: ids.join(',') } : {} }),
    staleTime: 0,
    gcTime: 0,
  })
}

/** Ask moss what a file holds. Nothing is stored. */
export function useReadRuleFile() {
  return useMutation({ mutationFn: (body: ApiBody<'post', '/api/v1/admin/rule-file-readings'>) => api.post('/api/v1/admin/rule-file-readings', { body }) })
}

/** Store what was taken from a file: all of it, or nothing. */
export function useImportRules() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (body: RuleImportInput) => api.post('/api/v1/admin/rule-file-imports', { body }),
    onSuccess: (stored) => Promise.all([
      stored.formats > 0 && queryClient.invalidateQueries({ queryKey: ['custom-formats'] }),
      stored.profiles > 0 && profilesChanged(queryClient),
      stored.qualities > 0 && queryClient.invalidateQueries({ queryKey: qualitiesQuery().queryKey }),
    ]),
  })
}
