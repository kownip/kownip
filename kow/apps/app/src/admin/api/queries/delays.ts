/* The delay profiles: how long a found release waits before kownip downloads it by itself. There is one, `default`. */
import { api, type components } from '@kow/shared'
import { useQuery } from '@tanstack/react-query'
import { useSaving } from '../useSaving'
import { acquisitionKeys } from './acquisitionKeys'

export type DelayProfile = components['schemas']['DelayProfile']
export type DelayProfileInput = components['schemas']['DelayProfileInput']

const putDelayProfile = ({ id, profile }: { id: string; profile: DelayProfileInput }) => api.put('/api/v1/admin/delay-profiles/{id}', { path: { id }, body: profile })

export const useDelayProfiles = () => useQuery({ queryKey: acquisitionKeys.delays, queryFn: () => api.get('/api/v1/admin/delay-profiles') })

/** Replaces a profile. moss looks at the waiting releases again at once, so the queue is read again too. */
export const useSaveDelayProfile = () => useSaving(putDelayProfile, [acquisitionKeys.delays, acquisitionKeys.downloadQueue])
