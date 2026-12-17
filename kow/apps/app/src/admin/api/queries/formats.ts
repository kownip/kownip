/* Hooks for custom formats and the release test. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, type ApiBody, type components } from '@kow/shared'
import { markOld } from '../../../changed'
import { qualityProfilesQuery } from '../../../queries/qualities'

type S = components['schemas']
export type CustomFormat = S['CustomFormat']
export type CustomFormatInput = S['CustomFormatInput']
export type FormatCondition = S['FormatCondition']
export type FormatScore = S['FormatScore']
export type CustomFormatTest = S['CustomFormatTest']

const FORMATS = ['custom-formats']
const PROFILES = qualityProfilesQuery().queryKey
/** A rename rewrites the naming patterns that name the format, and the title file lists show format names. */
const NAMED = [['naming'], ['title-files']]

const saveCustomFormat = (body: CustomFormatInput, id?: string) =>
  id ? api.put('/api/v1/admin/custom-formats/{id}', { path: { id }, body }) : api.post('/api/v1/admin/custom-formats', { body })
const deleteCustomFormat = (id: string) => api.delete('/api/v1/admin/custom-formats/{id}', { path: { id } })
const testCustomFormats = (body: ApiBody<'post', '/api/v1/admin/custom-format-tests'>) => api.post('/api/v1/admin/custom-format-tests', { body })

export function useCustomFormats() {
  return useQuery({ queryKey: FORMATS, queryFn: () => api.get('/api/v1/admin/custom-formats') })
}

/** Create a format, or replace the one with `id`. */
export function useSaveCustomFormat() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, format }: { id?: string; format: CustomFormatInput }) => saveCustomFormat(format, id),
    onSuccess: () => {
      markOld(queryClient, PROFILES, ...NAMED)
      return queryClient.invalidateQueries({ queryKey: FORMATS })
    },
  })
}

/** Delete a format. moss also removes its score from every profile, so the profiles reload too. */
export function useDeleteCustomFormat() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => deleteCustomFormat(id),
    onSuccess: () => {
      markOld(queryClient, ...NAMED)
      return Promise.all([
        queryClient.invalidateQueries({ queryKey: FORMATS }),
        queryClient.invalidateQueries({ queryKey: PROFILES }),
      ])
    },
  })
}

/** Parse a release name and see which formats match it. Nothing is stored. */
export function useTestRelease() {
  return useMutation({ mutationFn: testCustomFormats })
}
