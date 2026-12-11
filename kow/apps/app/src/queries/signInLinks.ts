import { api, type components } from '@kow/shared'

/* The outside accounts linked to the signed-in person (Sign-in & security). The portal's side is in
   `admin/api/queries/signInProviders.ts`. */

export type MySignInLink = components['schemas']['SignInLink']

export const listMySignInLinks = () => api.get('/api/v1/me/sign-in-links')
/** Answers the provider's address. moss wants a recent sign-in first (403 `recent_sign_in_required`). */
export const startSignInLink = (providerId: string) => api.post('/api/v1/me/sign-in-links/{provider_id}/start', { path: { provider_id: providerId } })
export const deleteMySignInLink = (id: string) => api.delete('/api/v1/me/sign-in-links/{id}', { path: { id } })
