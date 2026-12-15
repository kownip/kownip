import type { User, UserPatch } from '../../api/queries/users'
import type { FieldName, Refusal } from '../usersModel'

/* A card's draft holds only what the person changed: an undefined field is unchanged and shows the server's value. */

export const sameIds = (a: readonly string[], b: readonly string[]) => a.length === b.length && b.every((id) => a.includes(id))

export interface ProfileDraft { display_name?: string; email?: string; email_verified?: boolean }

const emailOf = (user: User, draft: ProfileDraft) => (draft.email ?? user.email ?? '').trim()
const emailChanged = (user: User, draft: ProfileDraft) => emailOf(user, draft) !== (user.email ?? '')

export function profileView(user: User, draft: ProfileDraft) {
  const email = draft.email ?? user.email ?? ''
  const has = emailOf(user, draft) !== ''
  // A changed email is unverified unless the same save says otherwise.
  const verified = has && (draft.email_verified ?? (emailChanged(user, draft) ? false : user.email_verified))
  return { display_name: draft.display_name ?? user.display_name, email, has, verified }
}

/** The fields that differ from the server. A cleared email is null. */
export function profilePatch(user: User, draft: ProfileDraft): UserPatch {
  const patch: UserPatch = {}
  const name = draft.display_name?.trim()
  if (name !== undefined && name !== user.display_name) patch.display_name = name
  const changed = emailChanged(user, draft)
  if (changed) patch.email = emailOf(user, draft) || null
  const { verified } = profileView(user, draft)
  if (changed ? verified : verified !== user.email_verified) patch.email_verified = verified
  return patch
}

export interface PermissionsDraft { is_admin?: boolean; request_advanced?: boolean }

export function permissionsView(user: User, draft: PermissionsDraft) {
  const admin = draft.is_admin ?? user.is_admin
  // An admin has every permission.
  const advanced = admin || (draft.request_advanced ?? user.permissions.includes('request_advanced'))
  return { admin, advanced }
}

export function permissionsPatch(user: User, draft: PermissionsDraft): UserPatch {
  const patch: UserPatch = {}
  if (draft.is_admin !== undefined && draft.is_admin !== user.is_admin) patch.is_admin = draft.is_admin
  const had = user.permissions.includes('request_advanced')
  if (draft.request_advanced !== undefined && draft.request_advanced !== had) {
    const others = user.permissions.filter((p) => p !== 'request_advanced')
    patch.permissions = draft.request_advanced ? [...others, 'request_advanced'] : others
  }
  return patch
}

export interface LibrariesDraft { library_ids?: string[] }

export const librariesPatch = (user: User, draft: LibrariesDraft): UserPatch =>
  draft.library_ids && !sameIds(draft.library_ids, user.library_ids) ? { library_ids: draft.library_ids } : {}

export const isEmpty = (patch: UserPatch) => Object.keys(patch).length === 0

/** The refusal for one field, or undefined when it is about another. */
export const fieldRefusal = (refusal: Refusal | undefined, field: FieldName) => (refusal?.field === field ? refusal.text : undefined)

/** The text that no shown field carries, for the foot of the card. */
export const cardRefusal = (refusal: Refusal | undefined, shown: FieldName[] = []) =>
  refusal && !(refusal.field && shown.includes(refusal.field)) ? refusal.text : undefined
