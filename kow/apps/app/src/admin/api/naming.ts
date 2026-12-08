/* Hooks for the file naming settings and a library's rename. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { libraryKeys } from '@kow/shared'
import { titleFilesChanged } from '../../changed'
import { applyRename, getNaming, previewRename, setNaming, testNaming, type NamingConfig } from './client'

const NAMING = ['naming']

export function useNaming() {
  return useQuery({ queryKey: NAMING, queryFn: getNaming })
}

export function useSaveNaming() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (config: NamingConfig) => setNaming(config),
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
