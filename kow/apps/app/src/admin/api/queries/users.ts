/* User admin (`/api/v1/admin/users`, `/admin/roles`, `/admin/libraries/{id}/access`). The server lists users,
   roles and access separately, so `loadDirectory` joins them into the shape the Users page draws: each user
   with their role ids and the libraries granted to them directly. That costs one request per user and per
   library on every refresh, which suits a home server; a server-side join is requested in MOSS-REQUESTS.md. */
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { api, listLibraries, useAuth, type ApiBody, type components } from '@kow/shared'
import { markOld } from '../../../changed'
import { oidcKeys } from './oidc'
import { accessKeyKeys } from './otherApps'
import { useGuardedMutation } from '../recentSignIn'

/** Keys of the directory (users with their roles and access) and of the plain user list. One edit marks both old. */
export const userKeys = { directory: ['directory'] as const, all: ['users'] as const, list: ['users', 'list'] as const }

type AdminUser = components['schemas']['AdminUser']

export interface User extends AdminUser {
  role_ids: string[]
  /** Libraries granted to this user directly, apart from their roles. */
  library_ids: string[]
}

export type Role = components['schemas']['Role']

export type UserCreate = ApiBody<'post', '/api/v1/admin/users'> & { role_ids: string[] }
/** A `password` is a reset: the server ends the user's sessions. */
export type UserPatch = ApiBody<'patch', '/api/v1/admin/users/{id}'> & { role_ids?: string[] }

/** The rules moss states in its plan (12): the page checks them first so a typo costs no request. */
export const USERNAME_RULE = /^[a-z0-9._-]{3,32}$/
export { PASSWORD_MIN, PASSWORD_MAX_BYTES, PASSWORD_HINT } from '@kow/shared'

/** Every user, following the cursor to the last page. */
async function allUsers(): Promise<AdminUser[]> {
  const users: AdminUser[] = []
  let cursor: string | undefined
  do {
    const page = await api.get('/api/v1/admin/users', { query: { limit: 200, cursor } })
    users.push(...page.items)
    cursor = page.next_cursor ?? undefined
  } while (cursor)
  return users
}

export interface Directory { users: User[]; roles: Role[] }

async function loadDirectory(): Promise<Directory> {
  const [users, roles, libraries] = await Promise.all([
    allUsers(),
    api.get('/api/v1/admin/roles'),
    listLibraries(),
  ])
  const [held, access] = await Promise.all([
    Promise.all(users.map((u) => api.get('/api/v1/admin/users/{id}/roles', { path: { id: u.id } }))),
    Promise.all(libraries.items.map((l) => api.get('/api/v1/admin/libraries/{id}/access', { path: { id: l.id } }).then((a) => [l.id, a] as const))),
  ])
  return {
    roles: roles.items,
    users: users.map((user, i) => ({
      ...user,
      role_ids: held[i]?.role_ids ?? [],
      library_ids: access.filter(([, a]) => a.user_ids.includes(user.id)).map(([id]) => id),
    })),
  }
}

const setRoles = (id: string, role_ids: string[]) => api.put('/api/v1/admin/users/{id}/roles', { path: { id }, body: { role_ids } })

export async function createUser(input: UserCreate): Promise<AdminUser> {
  const { role_ids, ...body } = input
  const user = await api.post('/api/v1/admin/users', { body })
  if (role_ids.length > 0) await setRoles(user.id, role_ids)
  return user
}

export async function updateUser(id: string, patch: UserPatch): Promise<AdminUser> {
  const { role_ids, ...fields } = patch
  const hasFields = Object.keys(fields).length > 0
  const user = await (hasFields ? api.patch('/api/v1/admin/users/{id}', { path: { id }, body: fields }) : api.get('/api/v1/admin/users/{id}', { path: { id } }))
  if (role_ids) await setRoles(id, role_ids)
  return user
}

/** The signed-in user, from the session. */
export function useMe(): { id: string | undefined } {
  const { state } = useAuth()
  return { id: state.status === 'signedIn' ? state.user.id : undefined }
}

function invalidate(client: QueryClient) {
  // The apps pages list users and roles, and an access key names its user.
  markOld(client, oidcKeys.all, accessKeyKeys.all)
  return Promise.all([client.invalidateQueries({ queryKey: userKeys.directory }), client.invalidateQueries({ queryKey: userKeys.all })])
}

/* Users and roles are two views of one load, so they share a query and the page never draws one without the other.
   No timer: they change only when an admin edits them, and each edit refetches. */
function useDirectory<T>(select: (directory: Directory) => T) {
  return useQuery({ queryKey: userKeys.directory, queryFn: loadDirectory, select })
}

export const useUsers = () => useDirectory((d) => d.users)
export const useRoles = () => useDirectory((d) => d.roles)

/** Just the users, without roles and library access: for a picker, where the directory's per-user requests would be
    waste. */
export const useUserList = () => useQuery({ queryKey: userKeys.list, queryFn: allUsers })

/* Creating a user, and some edits (see the spec of updateUser), need a recent sign-in: they ask "Confirm it's you". */
export function useCreateUser() {
  const client = useQueryClient()
  // Settled, not success: the user may exist even when the role step failed.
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
