/* Outside sign-in (`/api/v1/admin/sign-in-providers`, `/sign-in-approvals`, `/users/{id}/sign-in-links`): the
   OpenID Connect providers people sign in to kownip with, the accounts that wait for approval, and the outside
   accounts linked to a user. The client secret is write-only: moss says only whether one is stored. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, serverInfoKeys, signInProviders, useServerInfo, type components } from '@kow/shared'
import { useGuardedMutation } from '../recentSignIn'
import { userKeys } from './users'

export type SignInProvider = components['schemas']['SignInProvider']
export type SignInProviderInput = components['schemas']['SignInProviderInput']
export type SignInApproval = components['schemas']['SignInApproval']
export type SignInLink = components['schemas']['SignInLink']

export const signInKeys = {
  providers: ['sign-in-providers'] as const,
  approvals: ['sign-in-approvals'] as const,
  links: (userId: string) => ['sign-in-links', userId] as const,
}

export function useSignInProviders() {
  return useQuery({
    queryKey: signInKeys.providers,
    queryFn: () => api.get('/api/v1/admin/sign-in-providers').then((r) => [...r.items].sort((a, b) => a.position - b.position)),
  })
}

/** A save changes the buttons on the sign-in page, which come from the server info. */
function afterProviderChange(client: ReturnType<typeof useQueryClient>) {
  return Promise.all([
    client.invalidateQueries({ queryKey: signInKeys.providers }),
    client.invalidateQueries({ queryKey: serverInfoKeys.all }),
  ])
}

/** Adds or replaces a provider. It can need a recent sign-in: it asks "Confirm it's you". */
export function useSaveProvider() {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: ({ id, input }: { id?: string; input: SignInProviderInput }) =>
      id
        ? api.put('/api/v1/admin/sign-in-providers/{id}', { path: { id }, body: input })
        : api.post('/api/v1/admin/sign-in-providers', { body: input }),
    onSuccess: () => afterProviderChange(client),
  })
}

/** Deletes a provider. `removeLinks` also removes the links of the people who can sign in no other way. It needs a
    recent sign-in: it asks "Confirm it's you". */
export function useDeleteProvider() {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: ({ id, removeLinks }: { id: string; removeLinks?: boolean }) =>
      api.delete('/api/v1/admin/sign-in-providers/{id}', { path: { id }, query: removeLinks ? { dependents: 'remove' } : {} }),
    onSuccess: () => Promise.all([
      afterProviderChange(client),
      // The accounts it made that wait for approval go with it.
      client.invalidateQueries({ queryKey: signInKeys.approvals }),
      client.invalidateQueries({ queryKey: userKeys.directory }),
    ]),
  })
}

/** Runs discovery with the stored settings. Nothing is stored, but the provider's status changes. */
export function useTestProvider() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.post('/api/v1/admin/sign-in-providers/{id}/test', { path: { id } }),
    onSettled: () => client.invalidateQueries({ queryKey: signInKeys.providers }),
  })
}

/** The accounts that wait for approval, oldest first. The side rail's badge shares this query. It is asked once,
    and again every 30 s only while a provider is on: with none, no new account can arrive. */
export function useSignInApprovals() {
  const providersOn = signInProviders(useServerInfo().data).length > 0
  return useQuery({
    queryKey: signInKeys.approvals,
    queryFn: () => api.get('/api/v1/admin/sign-in-approvals').then((r) => r.items),
    refetchInterval: providersOn ? 30_000 : false,
  })
}

function afterApproval(client: ReturnType<typeof useQueryClient>) {
  return Promise.all([
    client.invalidateQueries({ queryKey: signInKeys.approvals }),
    client.invalidateQueries({ queryKey: signInKeys.providers }),
    client.invalidateQueries({ queryKey: userKeys.directory }),
  ])
}

/** Approving turns an account on. It needs a recent sign-in: it asks "Confirm it's you". */
export function useApproveSignIn() {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: (userId: string) => api.post('/api/v1/admin/sign-in-approvals/{user_id}/approve', { path: { user_id: userId } }),
    onSettled: () => afterApproval(client),
  })
}

/** Refusing deletes the account, which never signed in. It needs a recent sign-in: it asks "Confirm it's you". */
export function useRefuseSignIn() {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: (userId: string) => api.delete('/api/v1/admin/sign-in-approvals/{user_id}', { path: { user_id: userId } }),
    onSettled: () => afterApproval(client),
  })
}

export function useUserSignInLinks(userId: string) {
  return useQuery({
    queryKey: signInKeys.links(userId),
    queryFn: () => api.get('/api/v1/admin/users/{id}/sign-in-links', { path: { id: userId } }).then((r) => r.items),
  })
}

/** Unlinking ends the sessions that signed in through the link. It needs a recent sign-in: it asks "Confirm it's you". */
export function useUnlinkUser(userId: string) {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: (linkId: string) => api.delete('/api/v1/admin/users/{id}/sign-in-links/{link_id}', { path: { id: userId, link_id: linkId } }),
    onSettled: () => Promise.all([
      client.invalidateQueries({ queryKey: signInKeys.links(userId) }),
      client.invalidateQueries({ queryKey: signInKeys.providers }),
    ]),
  })
}
