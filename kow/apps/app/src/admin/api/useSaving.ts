import { type QueryClient, useQueryClient, useMutation } from '@tanstack/react-query'

/** A mutation that refreshes the lists named by `refresh` when it succeeds. `changed` marks what other screens show. */
export function useSaving<A, R>(fn: (args: A) => Promise<R>, refresh: string[][], changed?: (client: QueryClient) => void) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: fn,
    onSuccess: () => {
      changed?.(queryClient)
      return Promise.all(refresh.map((key) => queryClient.invalidateQueries({ queryKey: key })))
    },
  })
}
