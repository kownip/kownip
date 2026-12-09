/* Hooks for the file naming settings and a library's rename. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, libraryKeys, type components } from '@kow/shared'
import { titleFilesChanged } from '../../../changed'

type S = components['schemas']
export type NamingConfig = S['NamingConfig']
export type NamingSettings = S['NamingSettings']
export type NamingTest = S['NamingTest']
export type RenamePreview = S['RenamePreview']
export type RenameItem = S['RenameItem']
export type RenameResult = S['RenameResult']

const NAMING = ['naming']

/** The names a config makes for moss's sample movie and episode. Nothing is saved. */
const testNaming = (config: NamingConfig) => api.post('/api/v1/admin/naming/test', { body: { config } })
/** What a rename of the library would do. Nothing changes; the plan is good for ten minutes. */
const previewRename = (id: string, folders: boolean) => api.post('/api/v1/admin/libraries/{id}/rename-preview', { path: { id }, body: { folders } })
/** Do the `move` items of a plan. A plan is used once. */
const applyRename = (id: string, planId: string) => api.post('/api/v1/admin/libraries/{id}/rename', { path: { id }, body: { plan_id: planId } })

export function useNaming() {
  return useQuery({ queryKey: NAMING, queryFn: () => api.get('/api/v1/admin/naming') })
}

export function useSaveNaming() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (body: NamingConfig) => api.put('/api/v1/admin/naming', { body }),
    onSuccess: (saved) => queryClient.setQueryData(NAMING, saved),
  })
}

/** The sample names an unsaved config makes. */
export function useTestNaming() {
  return useMutation({ mutationFn: testNaming })
}

export function usePreviewRename() {
  return useMutation({ mutationFn: ({ libraryId, folders }: { libraryId: string; folders: boolean }) => previewRename(libraryId, folders) })
}

/** Apply a plan. Paths change, so every library list reloads. */
export function useApplyRename() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ libraryId, planId }: { libraryId: string; planId: string }) => applyRename(libraryId, planId),
    onSuccess: () => {
      titleFilesChanged(queryClient)
      return queryClient.invalidateQueries({ queryKey: libraryKeys.all })
    },
  })
}
