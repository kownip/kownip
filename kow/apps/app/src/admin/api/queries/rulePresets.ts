/* Hooks for the ready-made quality profiles that are part of moss (the TRaSH Guides). Storing one is `useImportRules`. */
import { useQuery } from '@tanstack/react-query'
import { api, type components } from '@kow/shared'

type S = components['schemas']
export type RulePresets = S['RulePresets']
export type RulePreset = RulePresets['items'][number]
export type RulePresetKind = S['RulePresetKind']
export type RulePresetReading = S['RulePresetReading']
export type RulePresetGroup = RulePresetReading['groups'][number]
export type RulePresetSource = S['RulePresetSource']
export type RuleOrigin = S['RuleOrigin']

/** The list changes only with moss itself. */
export const useRulePresets = () =>
  useQuery({ queryKey: ['rule-presets'], queryFn: () => api.get('/api/v1/admin/rule-presets'), staleTime: Infinity })

/** One preset, compared with the formats that are here now. It is read again each time it is shown. */
export function useRulePreset(id: string | undefined) {
  return useQuery({
    queryKey: ['rule-preset', id],
    queryFn: () => api.get('/api/v1/admin/rule-presets/{id}', { path: { id: id! } }),
    enabled: id !== undefined,
    staleTime: 0,
    gcTime: 0,
    // A new reading while a person chooses would change the list under them.
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
}
