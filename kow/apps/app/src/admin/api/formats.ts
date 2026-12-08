/* Hooks for custom formats and the release test. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  createCustomFormat, deleteCustomFormat, listCustomFormats, replaceCustomFormat, testCustomFormats,
  type CustomFormatInput,
} from './client'
import { markOld } from '../../changed'

const FORMATS = ['custom-formats']
const PROFILES = ['quality-profiles']

export function useCustomFormats() {
  return useQuery({ queryKey: FORMATS, queryFn: listCustomFormats })
}

/** Create a format, or replace the one with `id`. */
export function useSaveCustomFormat() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, format }: { id?: string; format: CustomFormatInput }) =>
      id ? replaceCustomFormat(id, format) : createCustomFormat(format),
    onSuccess: () => {
      markOld(queryClient, PROFILES)
      return queryClient.invalidateQueries({ queryKey: FORMATS })
    },
  })
}

/** Delete a format. moss also removes its score from every profile, so the profiles reload too. */
export function useDeleteCustomFormat() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => deleteCustomFormat(id),
    onSuccess: () => Promise.all([
      queryClient.invalidateQueries({ queryKey: FORMATS }),
      queryClient.invalidateQueries({ queryKey: PROFILES }),
    ]),
  })
}

/** Parse a release name and see which formats match it. Nothing is stored. */
export function useTestRelease() {
  return useMutation({ mutationFn: testCustomFormats })
}
