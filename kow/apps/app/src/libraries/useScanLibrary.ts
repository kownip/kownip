// Scan one library from its page (an admin only). The portal has its own copy in admin/api/hooks.ts; this one keeps
// the admin chunk out of the app's bundle.
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { jobsChanged } from '../changed'
import { describeError, libraryKeys, request, useToast, type components } from '@kow/shared'

type JobStarted = components['schemas']['JobStarted']

export function useScanLibrary() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (id: string) => request<JobStarted>(`/api/v1/libraries/${encodeURIComponent(id)}/scan`, { method: 'POST' }),
    onSuccess: (started, id) => {
      toast(started?.promoted ? 'Already running, moved to the front.' : 'Scan started.')
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: ['jobs'] })
      void queryClient.invalidateQueries({ queryKey: ['scan', id] })
      void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
    },
    onError: (error) => toast(describeError(error, "Couldn't start the scan").message),
  })
}
