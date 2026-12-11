import { api, type components } from '@kow/shared'

/* Signing in to another app through this server, as the user sees it. The portal's side is in `admin/api/queries/oidc.ts`. */

export type Interaction = components['schemas']['OIDCInteraction']
export type ConnectedApp = components['schemas']['OIDCApp']

export const loadInteraction = (id: string) => api.get('/api/v1/oidc/interactions/{id}', { path: { id } })
export const completeInteraction = (id: string, approve: boolean) => api.post('/api/v1/oidc/interactions/{id}/complete', { path: { id }, body: { approve } })
export const loadLogout = (id: string) => api.get('/api/v1/oidc/logouts/{id}', { path: { id } })
export const completeLogout = (id: string, confirm: boolean) => api.post('/api/v1/oidc/logouts/{id}/complete', { path: { id }, body: { confirm } })
export const listConnectedApps = () => api.get('/api/v1/me/oidc/apps')
export const disconnectApp = (id: string) => api.delete('/api/v1/me/oidc/apps/{client_id}', { path: { client_id: id } })
