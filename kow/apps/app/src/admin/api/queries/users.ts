/* User admin (`/api/v1/admin/users`, `/api/v1/admin/users/{id}/libraries`). */
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { api, useAuth, type ApiBody, type components } from '@kow/shared'
import { markOld } from '../../../changed'
import { oidcKeys } from './oidc'
import { accessKeyKeys } from './otherApps'
import { useGuardedMutation } from '../recentSignIn'

export const userKeys = { all: ['users'] as const }

export type User = components['schemas']['AdminUser']

export type UserCreate = ApiBody<'post', '/api/v1/admin/users'> & { library_ids?: string[] }
/** A `password` is a reset: the server ends the user's sessions. */
export type UserPatch = ApiBody<'patch', '/api/v1/admin/users/{id}'> & { library_ids?: string[] }

/** The rules moss states in its plan (12): the page checks them first so a typo costs no request. */
export const USERNAME_RULE = /^[a-z0-9._-]{3,32}$/
export { PASSWORD_MIN, PASSWORD_MAX_BYTES, PASSWORD_HINT } from '@kow/shared'

/** Every user, following the cursor to the last page. */
async function allUsers(): Promise<User[]> {
  const users: User[] = []
  let cursor: string | undefined
  do {
    const page = await api.get('/api/v1/admin/users', { query: { limit: 200, cursor } })
    users.push(...page.items)
    cursor = page.next_cursor ?? undefined
  } while (cursor)
  return users
}

const setUserLibraries = (id: string, library_ids: string[]) =>
  api.put('/api/v1/admin/users/{id}/libraries', { path: { id }, body: { library_ids } })

export async function createUser(input: UserCreate): Promise<User> {
  const { library_ids, ...body } = input
  const user = await api.post('/api/v1/admin/users', { body })
  if (!user.is_admin && library_ids && library_ids.length > 0) {
    await setUserLibraries(user.id, library_ids)
  }
  return library_ids ? { ...user, library_ids: user.is_admin ? [] : library_ids } : user
}

export async function updateUser(id: string, patch: UserPatch): Promise<User> {
  const { library_ids, ...fields } = patch
  const hasFields = Object.keys(fields).length > 0
  let user = await (hasFields
    ? api.patch('/api/v1/admin/users/{id}', { path: { id }, body: fields })
    : api.get('/api/v1/admin/users/{id}', { path: { id } }))
  if (library_ids !== undefined) {
    const saved = await setUserLibraries(id, library_ids)
    user = { ...user, library_ids: saved.library_ids }
  }
  return user
}

/** The signed-in user, from the session. */
export function useMe(): { id: string | undefined } {
  const { state } = useAuth()
  return { id: state.status === 'signedIn' ? state.user.id : undefined }
}

function invalidate(client: QueryClient) {
  markOld(client, oidcKeys.all, accessKeyKeys.all)
  return client.invalidateQueries({ queryKey: userKeys.all })
}

export const useUsers = () => useQuery({ queryKey: userKeys.all, queryFn: allUsers })
export const useUserList = useUsers

/* Creating a user, and some edits (see the spec of updateUser), need a recent sign-in: they ask "Confirm it's you". */
export function useCreateUser() {
  const client = useQueryClient()
  // Settled, not success: the user may exist even when the library step failed.
  return useGuardedMutation({ mutationFn: createUser, onSettled: () => invalidate(client) })
}

export function useUpdateUser() {
  const client = useQueryClient()
  return useGuardedMutation({
    mutationFn: ({ id, patch }: { id: string; patch: UserPatch }) => updateUser(id, patch),
    onSettled: () => invalidate(client),
  })
}

export type LoginCode = components['schemas']['LoginCode']

/** A one-time sign-in code for a user. It is shown once; creating one cancels the user's earlier unused codes. It
    needs a recent sign-in. */
export const useCreateLoginCode = () =>
  useGuardedMutation({
    mutationFn: ({ id, ttl_minutes }: { id: string; ttl_minutes: number }) =>
      api.post('/api/v1/admin/users/{id}/login-codes', { path: { id }, body: { ttl_minutes } }),
  })

/** The link to hand over. The portal and the app share one page and one hash router, so the link keeps this page's
    address, whatever folder it is served from, and changes only the route. */
export const loginLink = (code: string) => `${window.location.origin}${window.location.pathname}#/login/code/${encodeURIComponent(code)}`
