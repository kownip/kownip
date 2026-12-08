/* Apps that sign in through this server (`/api/v1/admin/oidc/*`): the clients, their secrets, a claims preview and
   the signing key. Secrets are never kept in a query: the create calls return them once to the caller. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { markOld } from '../../changed'
import { oidcKeys } from './queries/oidc'
import { ApiError, request, useServerInfo, type components } from '@kow/shared'

export type OIDCClient = components['schemas']['OIDCClient']
export type OIDCClientInput = components['schemas']['OIDCClientInput']
export type OIDCClientSecret = components['schemas']['OIDCClientSecret']
export type Role = components['schemas']['Role']
export type AdminUser = components['schemas']['AdminUser']

export interface ClaimsPreview {
  allowed: boolean
  id_token: Record<string, unknown>
  userinfo: Record<string, unknown>
  access_token: Record<string, unknown>
}

const ADMIN = '/api/v1/admin'
const CLIENTS = `${ADMIN}/oidc/clients`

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
    queryFn: () => request<{ items: OIDCClient[] }>(CLIENTS).then((r) => r.items),
    enabled,
  })
}

export function useSaveClient() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: ({ id, input }: { id?: string; input: OIDCClientInput }) =>
      id
        ? request<OIDCClient>(`${CLIENTS}/${encodeURIComponent(id)}`, { method: 'PUT', body: input }).then((c) => ({ client: c, secret: null as string | null }))
        : request<{ client: OIDCClient; secret: string | null }>(CLIENTS, { method: 'POST', body: input }),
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
    mutationFn: (id: string) => request<void>(`${CLIENTS}/${encodeURIComponent(id)}`, { method: 'DELETE' }),
    onSuccess: () => client.invalidateQueries({ queryKey: oidcKeys.clients }),
  })
}

export function useClientSecrets(id: string, enabled: boolean) {
  return useQuery({
    queryKey: oidcKeys.secrets(id),
    queryFn: () => request<{ items: OIDCClientSecret[] }>(`${CLIENTS}/${encodeURIComponent(id)}/secrets`).then((r) => r.items),
    enabled,
  })
}

export function useAddSecret(id: string) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: () => request<OIDCClientSecret & { secret: string }>(`${CLIENTS}/${encodeURIComponent(id)}/secrets`, { method: 'POST' }),
    onSettled: () => client.invalidateQueries({ queryKey: oidcKeys.secrets(id) }),
  })
}

export function useDeleteSecret(id: string) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (secretId: string) => request<void>(`${CLIENTS}/${encodeURIComponent(id)}/secrets/${encodeURIComponent(secretId)}`, { method: 'DELETE' }),
    onSettled: () => client.invalidateQueries({ queryKey: oidcKeys.secrets(id) }),
  })
}

export function useClaimsPreview(id: string, userId: string | undefined) {
  return useQuery({
    queryKey: oidcKeys.preview(id, userId),
    queryFn: () => request<ClaimsPreview>(`${CLIENTS}/${encodeURIComponent(id)}/preview/${encodeURIComponent(userId ?? '')}`),
    enabled: !!userId,
  })
}

export const useRotateKey = () =>
  useMutation({ mutationFn: () => request<{ kid: string }>(`${ADMIN}/oidc/keys/rotate`, { method: 'POST' }) })

/** The roles for the allowed-roles picker. */
export function useOidcRoles() {
  return useQuery({ queryKey: ['oidc', 'roles'], queryFn: () => request<{ items: Role[] }>(`${ADMIN}/roles`).then((r) => r.items) })
}

/** The first page of users, for the preview picker. */
export function useOidcUsers(enabled: boolean) {
  return useQuery({
    queryKey: ['oidc', 'users'],
    queryFn: () => request<{ items: AdminUser[] }>(`${ADMIN}/users?limit=200`).then((r) => r.items),
    enabled,
  })
}

/** The issuer, from the discovery document, for the setup help. */
export function useDiscovery(enabled: boolean) {
  return useQuery({
    queryKey: ['oidc', 'discovery'],
    queryFn: () => request<{ issuer: string }>('/.well-known/openid-configuration'),
    enabled,
    staleTime: 300_000,
  })
}
