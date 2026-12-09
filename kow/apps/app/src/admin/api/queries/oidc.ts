/* Apps that sign in through this server (`/api/v1/admin/oidc/*`): the clients, their secrets, a claims preview and
   the signing key. Secrets are never kept in a query: the create calls return them once to the caller. */
import { skipToken, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ApiError, api, useServerInfo, type ApiAnswer, type components } from '@kow/shared'
import { markOld } from '../../../changed'

/** Keys of the apps. A save marks the list and the claims preview old. */
export const oidcKeys = {
  all: ['oidc'] as const,
  clients: ['oidc', 'clients'] as const,
  secrets: (clientId: string) => ['oidc', 'secrets', clientId] as const,
  previews: ['oidc', 'preview'] as const,
  preview: (clientId: string, userId: string | undefined) => ['oidc', 'preview', clientId, userId] as const,
}

export type OIDCClient = components['schemas']['OIDCClient']
export type OIDCClientInput = components['schemas']['OIDCClientInput']
export type OIDCClientSecret = components['schemas']['OIDCClientSecret']
export type Role = components['schemas']['Role']

export type ClaimsPreview = ApiAnswer<'get', '/api/v1/admin/oidc/clients/{id}/preview/{user_id}'>

/** moss answers 404 `not_found` with resource `oidc` when it is not an OpenID Connect provider. */
export function isProviderOff(error: unknown): boolean {
  if (!(error instanceof ApiError) || error.status !== 404) return false
  const details = error.details
  return typeof details === 'object' && details !== null && (details as { resource?: unknown }).resource === 'oidc'
}

/** Whether this server is a provider: the server info says, and a refused list confirms. */
export function useProviderOn(): { known: boolean; on: boolean } {
  const info = useServerInfo()
  return { known: info.data !== undefined, on: info.data?.oidc_provider === true }
}

export function useOidcClients(enabled: boolean) {
  return useQuery({
    queryKey: oidcKeys.clients,
    queryFn: () => api.get('/api/v1/admin/oidc/clients').then((r) => r.items),
    enabled,
  })
}

export function useSaveClient() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: ({ id, input }: { id?: string; input: OIDCClientInput }) =>
      id
        ? api.put('/api/v1/admin/oidc/clients/{id}', { path: { id }, body: input }).then((c) => ({ client: c, secret: null }))
        : api.post('/api/v1/admin/oidc/clients', { body: input }),
    onSuccess: () => {
      // The preview shows what the saved client gives an app.
      markOld(client, oidcKeys.previews)
      return client.invalidateQueries({ queryKey: oidcKeys.clients })
    },
  })
}

export function useDeleteClient() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.delete('/api/v1/admin/oidc/clients/{id}', { path: { id } }),
    onSuccess: () => client.invalidateQueries({ queryKey: oidcKeys.clients }),
  })
}

export function useClientSecrets(id: string, enabled: boolean) {
  return useQuery({
    queryKey: oidcKeys.secrets(id),
    queryFn: () => api.get('/api/v1/admin/oidc/clients/{id}/secrets', { path: { id } }).then((r) => r.items),
    enabled,
  })
}

export function useAddSecret(id: string) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: () => api.post('/api/v1/admin/oidc/clients/{id}/secrets', { path: { id } }),
    onSettled: () => client.invalidateQueries({ queryKey: oidcKeys.secrets(id) }),
  })
}

export function useDeleteSecret(id: string) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (secretId: string) => api.delete('/api/v1/admin/oidc/clients/{id}/secrets/{secret_id}', { path: { id, secret_id: secretId } }),
    onSettled: () => client.invalidateQueries({ queryKey: oidcKeys.secrets(id) }),
  })
}

export function useClaimsPreview(id: string, userId: string | undefined) {
  return useQuery({
    queryKey: oidcKeys.preview(id, userId),
    queryFn: userId ? () => api.get('/api/v1/admin/oidc/clients/{id}/preview/{user_id}', { path: { id, user_id: userId } }) : skipToken,
  })
}

export const useRotateKey = () =>
  useMutation({ mutationFn: () => api.post('/api/v1/admin/oidc/keys/rotate') })

/** The roles for the allowed-roles picker. */
export function useOidcRoles() {
  return useQuery({ queryKey: ['oidc', 'roles'], queryFn: () => api.get('/api/v1/admin/roles').then((r) => r.items) })
}

/** The first page of users, for the preview picker. */
export function useOidcUsers(enabled: boolean) {
  return useQuery({
    queryKey: ['oidc', 'users'],
    queryFn: () => api.get('/api/v1/admin/users', { query: { limit: 200 } }).then((r) => r.items),
    enabled,
  })
}

/** The issuer, from the discovery document, for the setup help. */
export function useDiscovery(enabled: boolean) {
  return useQuery({
    queryKey: ['oidc', 'discovery'],
    // Spec gap: the document's fields, `issuer` among them, are only in its description.
    queryFn: () => api.get('/.well-known/openid-configuration').then((doc) => doc as { issuer: string }),
    enabled,
    staleTime: 300_000,
  })
}
