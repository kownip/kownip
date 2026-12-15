import { api, type components } from '@kow/shared'

/* Signing in a device with no keyboard (a TV app): the user types the code the device shows, then approves or denies it. */

export type DeviceSignIn = components['schemas']['DeviceSignIn']

export const findDeviceSignIn = (code: string) => api.get('/api/v1/me/device-sign-in/{code}', { path: { code } })
export const approveDeviceSignIn = (code: string) => api.post('/api/v1/me/device-sign-in/{code}/approve', { path: { code } })
export const denyDeviceSignIn = (code: string) => api.post('/api/v1/me/device-sign-in/{code}/deny', { path: { code } })
