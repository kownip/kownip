import { request, type components } from '@kow/shared'

export type Interaction = components['schemas']['OIDCInteraction']
export type InteractionResult = components['schemas']['OIDCInteractionResult']
export type ConnectedApp = components['schemas']['OIDCApp']

const id = encodeURIComponent

export const loadInteraction = (interaction: string) => request<Interaction>(`/api/v1/oidc/interactions/${id(interaction)}`)
export const completeInteraction = (interaction: string, approve: boolean) =>
  request<InteractionResult>(`/api/v1/oidc/interactions/${id(interaction)}/complete`, { method: 'POST', body: { approve } })
export const loadLogout = (logout: string) => request<components['schemas']['OIDCLogout']>(`/api/v1/oidc/logouts/${id(logout)}`)
export const completeLogout = (logout: string, confirm: boolean) =>
  request<components['schemas']['OIDCLogoutResult']>(`/api/v1/oidc/logouts/${id(logout)}/complete`, { method: 'POST', body: { confirm } })
export const listConnectedApps = () => request<{ apps: ConnectedApp[] }>('/api/v1/me/oidc/apps')
export const disconnectApp = (clientId: string) => request<void>(`/api/v1/me/oidc/apps/${id(clientId)}`, { method: 'DELETE' })
