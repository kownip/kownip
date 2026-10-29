/* User admin (`/api/v1/admin/users`, `/admin/roles`). moss's spec 0.25.0 has login, logout and me only; the
   admin routes are planned as moss 12.6 and 12.7 (MOSS-REQUESTS.md, 15). Until they are served this file
   answers from an in-memory fixture, with moss's planned error codes, so the Users page is built against the
   real contract. When the routes land, replace the bodies of the functions below with `request` calls and the
   shapes with the generated types; nothing outside this file changes. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ApiError } from './client'
import { useRefreshInterval } from '../prefs'

export interface User {
  id: string
  username: string
  display_name: string
  is_admin: boolean
  disabled: boolean
  created_at: string
  /** The newest session activity; null if the user never signed in. */
  last_seen_at: string | null
  role_ids: string[]
  /** Libraries granted to this user directly, apart from their roles. */
  library_ids: string[]
}

export interface Role {
  id: string
  name: string
  member_count: number
  library_ids: string[]
}

export interface UserCreate {
  username: string
  display_name: string
  password: string
  is_admin: boolean
  role_ids: string[]
}

export interface UserPatch {
  display_name?: string
  is_admin?: boolean
  disabled?: boolean
  role_ids?: string[]
  /** A reset: moss revokes the user's sessions. */
  password?: string
}

/** The rules moss states in its plan (12): the page checks them first so a typo costs no request. */
export const USERNAME_RULE = /^[a-z0-9._-]{3,32}$/
export const PASSWORD_MIN = 12
export const PASSWORD_MAX_BYTES = 1024

const ago = (hours: number) => new Date(Date.now() - hours * 36e5).toISOString()
const seed = (): { users: User[]; roles: Role[] } => ({
  roles: [
    { id: 'r-family', name: 'family', member_count: 2, library_ids: ['movies', 'home-videos'] },
    { id: 'r-normal', name: 'normal', member_count: 2, library_ids: ['movies', 'shows'] },
  ],
  users: [
    { id: 'u-ada', username: 'ada', display_name: 'Ada Lovelace', is_admin: true, disabled: false, created_at: '2026-01-04T09:12:00Z', last_seen_at: ago(0.2), role_ids: [], library_ids: [] },
    { id: 'u-grace', username: 'grace', display_name: 'Grace Hopper', is_admin: true, disabled: false, created_at: '2026-01-04T09:40:00Z', last_seen_at: ago(30), role_ids: [], library_ids: [] },
    { id: 'u-linus', username: 'linus', display_name: 'Linus', is_admin: false, disabled: false, created_at: '2026-03-18T18:02:00Z', last_seen_at: ago(5), role_ids: ['r-family', 'r-normal'], library_ids: [] },
    { id: 'u-margaret', username: 'margaret.h', display_name: 'Margaret Hamilton', is_admin: false, disabled: false, created_at: '2026-05-02T12:30:00Z', last_seen_at: ago(96), role_ids: ['r-family', 'r-normal'], library_ids: [] },
    { id: 'u-guest', username: 'guest', display_name: 'Guest', is_admin: false, disabled: false, created_at: '2026-10-28T20:15:00Z', last_seen_at: null, role_ids: [], library_ids: [] },
    { id: 'u-old', username: 'tim', display_name: 'Tim', is_admin: false, disabled: true, created_at: '2026-02-11T08:00:00Z', last_seen_at: ago(24 * 60), role_ids: ['r-normal'], library_ids: [] },
  ],
})

let store = seed()
/** Tests start each case from the seed. */
export const resetUsersFixture = () => { store = seed() }

/** The signed-in user. moss 12.2's `GET /api/v1/auth/me` returns it; the fixture says Ada. */
export function useMe() {
  return { id: 'u-ada' }
}

const later = <T,>(value: () => T): Promise<T> => new Promise((resolve, reject) => {
  setTimeout(() => {
    try { resolve(value()) } catch (error) { reject(error) }
  }, 0)
})

const refuse = (status: number, code: string, field?: string): never => {
  throw new ApiError(status, code, code, field ? { field } : undefined)
}

const enabledAdmins = (users: User[]) => users.filter((u) => u.is_admin && !u.disabled).length

const recount = () => {
  for (const role of store.roles) role.member_count = store.users.filter((u) => u.role_ids.includes(role.id)).length
}

const validPassword = (password: string) =>
  password.length >= PASSWORD_MIN && new TextEncoder().encode(password).length <= PASSWORD_MAX_BYTES

export const listUsers = () => later(() => store.users.map((u) => ({ ...u })))
export const listRoles = () => later(() => store.roles.map((r) => ({ ...r })))

export const createUser = (input: UserCreate) => later(() => {
  if (!USERNAME_RULE.test(input.username)) refuse(400, 'invalid_user', 'username')
  if (!input.display_name.trim() || input.display_name.length > 200) refuse(400, 'invalid_user', 'display_name')
  if (!validPassword(input.password)) refuse(400, 'invalid_user', 'password')
  if (store.users.some((u) => u.username === input.username)) refuse(409, 'username_taken', 'username')
  const user: User = {
    id: `u-${input.username}`, username: input.username, display_name: input.display_name.trim(),
    is_admin: input.is_admin, disabled: false, created_at: new Date().toISOString(), last_seen_at: null,
    role_ids: input.role_ids, library_ids: [],
  }
  store.users = [...store.users, user]
  recount()
  return { ...user }
})

export const updateUser = (id: string, patch: UserPatch) => later(() => {
  const user = store.users.find((u) => u.id === id)
  if (!user) return refuse(404, 'not_found')
  if (patch.display_name !== undefined && (!patch.display_name.trim() || patch.display_name.length > 200)) refuse(400, 'invalid_user', 'display_name')
  if (patch.password !== undefined && !validPassword(patch.password)) refuse(400, 'invalid_user', 'password')
  const next = { ...user, ...patch }
  delete (next as Partial<UserPatch>).password
  if (user.is_admin && !user.disabled && !(next.is_admin && !next.disabled) && enabledAdmins(store.users) === 1) refuse(409, 'last_admin')
  store.users = store.users.map((u) => (u.id === id ? next : u))
  recount()
  return { ...next }
})

const invalidate = (client: ReturnType<typeof useQueryClient>) => {
  void client.invalidateQueries({ queryKey: ['users'] })
  void client.invalidateQueries({ queryKey: ['roles'] })
}

export function useUsers() {
  const refresh = useRefreshInterval()
  return useQuery({ queryKey: ['users'], queryFn: listUsers, refetchInterval: refresh })
}

export function useRoles() {
  return useQuery({ queryKey: ['roles'], queryFn: listRoles })
}

export function useCreateUser() {
  const client = useQueryClient()
  return useMutation({ mutationFn: createUser, onSuccess: () => invalidate(client) })
}

export function useUpdateUser() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: ({ id, patch }: { id: string; patch: UserPatch }) => updateUser(id, patch),
    onSuccess: () => invalidate(client),
  })
}
