import { useId, useState, type FormEvent } from 'react'
import { PASSWORD_MIN, USERNAME_RULE, useCreateUser, useUpdateUser, type Role, type User } from '../api/queries/users'
import { ConfirmDialog, Drawer, Switch } from '@kow/shared'
import {
  PASSWORD_HINT,
  USERNAME_HINT,
  refusalFor,
  type FieldName,
  type Refusal,
} from './usersModel'
import { SignInLink } from './SignInLink'
import { UserSignInLinks } from './UserSignInLinks'
import '../components/ListPage.css'

interface UserDrawerProps {
  /** The person being edited; omit to add one. */
  user?: User
  roles: Role[]
  /** Land in the password field, for "Reset password" from the row menu. */
  focus?: 'password'
  onClose: () => void
  onSaved: (message: string) => void
}

/** Add or edit a person. Each of moss's refusals shows beside the field it names; the rest show above the
    buttons. The username is fixed once the person exists. */
export function UserDrawer({ user, roles, focus, onClose, onSaved }: UserDrawerProps) {
  const create = useCreateUser()
  const update = useUpdateUser()
  const ids = { username: useId(), display_name: useId(), password: useId() }
  const [username, setUsername] = useState(user?.username ?? '')
  const [displayName, setDisplayName] = useState(user?.display_name ?? '')
  const [password, setPassword] = useState('')
  const [isAdmin, setIsAdmin] = useState(user?.is_admin ?? false)
  const [roleIds, setRoleIds] = useState<string[]>(user?.role_ids ?? [])
  const [refusal, setRefusal] = useState<Refusal>()
  const [disabling, setDisabling] = useState(false)
  const pending = create.isPending || update.isPending

  const fail = (error: unknown) => setRefusal(refusalFor(error))
  const edit = () => setRefusal(undefined)
  const toggleRole = (id: string, on: boolean) => {
    setRoleIds((current) => (on ? [...current, id] : current.filter((r) => r !== id)))
    edit()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const name = displayName.trim()
    if (!user && !USERNAME_RULE.test(username)) return setRefusal({ field: 'username', text: USERNAME_HINT })
    if (!name) return setRefusal({ field: 'display_name', text: 'Give the person a name.' })
    const wants = !user || password !== ''
    if (wants && password.length < PASSWORD_MIN) return setRefusal({ field: 'password', text: PASSWORD_HINT })
    setRefusal(undefined)
    if (!user) {
      create.mutate(
        { username, display_name: name, password, is_admin: isAdmin, role_ids: isAdmin ? [] : roleIds },
        { onSuccess: (made) => onSaved(`Added ${made.display_name}.`), onError: fail },
      )
      return
    }
    update.mutate(
      {
        id: user.id,
        patch: {
          display_name: name,
          is_admin: isAdmin,
          role_ids: isAdmin ? [] : roleIds,
          ...(password ? { password } : {}),
        },
      },
      { onSuccess: (saved) => onSaved(`Saved ${saved.display_name}.`), onError: fail },
    )
  }

  const disable = () => {
    if (!user) return
    update.mutate(
      { id: user.id, patch: { disabled: true } },
      {
        onSuccess: (saved) => onSaved(`Disabled ${saved.display_name}. They are signed out.`),
        onError: (error) => { setDisabling(false); fail(error) },
      },
    )
  }

  const fieldError = (field: FieldName) => (refusal?.field === field ? refusal.text : undefined)
  const describedBy = (field: FieldName, hint?: string) =>
    [hint, fieldError(field) ? `${ids[field]}-error` : undefined].filter(Boolean).join(' ') || undefined
  const errorFor = (field: FieldName) =>
    fieldError(field) && (
      <p className="form-error" id={`${ids[field]}-error`} role="alert">{fieldError(field)}</p>
    )
  const formError = refusal && !refusal.field ? refusal.text : undefined
  const title = user ? `Edit ${user.display_name}` : 'Add user'

  return (
    <Drawer title={title} onClose={onClose}>
      <form className="edit-form" onSubmit={submit} aria-label={title}>
        <div className="field">
          <label htmlFor={ids.username}>Username</label>
          <input
            id={ids.username}
            value={username}
            onChange={(e) => { setUsername(e.target.value.toLowerCase()); edit() }}
            readOnly={!!user}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            aria-invalid={fieldError('username') ? true : undefined}
            aria-describedby={describedBy('username', user ? undefined : `${ids.username}-hint`)}
            data-autofocus={user ? undefined : ''}
          />
          {!user && <span className="field-hint" id={`${ids.username}-hint`}>{USERNAME_HINT}</span>}
          {errorFor('username')}
        </div>
        <div className="field">
          <label htmlFor={ids.display_name}>Display name</label>
          <input
            id={ids.display_name}
            value={displayName}
            onChange={(e) => { setDisplayName(e.target.value); edit() }}
            maxLength={100}
            autoComplete="off"
            aria-invalid={fieldError('display_name') ? true : undefined}
            aria-describedby={describedBy('display_name')}
            data-autofocus={user && !focus ? '' : undefined}
          />
          {errorFor('display_name')}
        </div>
        <div className="field">
          <label htmlFor={ids.password}>{user ? 'New password' : 'Password'}</label>
          <input
            id={ids.password}
            type="password"
            value={password}
            onChange={(e) => { setPassword(e.target.value); edit() }}
            autoComplete="new-password"
            aria-invalid={fieldError('password') ? true : undefined}
            aria-describedby={describedBy('password', `${ids.password}-hint`)}
            data-autofocus={focus === 'password' ? '' : undefined}
          />
          <span className="field-hint" id={`${ids.password}-hint`}>
            {user ? `Leave empty to keep it. A new one signs them out everywhere. ${PASSWORD_HINT}` : PASSWORD_HINT}
          </span>
          {errorFor('password')}
        </div>

        <fieldset className="user-access">
          <legend>Access</legend>
          <Switch label="Admin" checked={isAdmin} onChange={(on) => { setIsAdmin(on); edit() }} />
          <span className="field-hint">
            {isAdmin
              ? 'Admins see every library and manage users.'
              : roleIds.length === 0
                ? 'With no role they see nothing until you give them one.'
                : 'They see the libraries their roles allow.'}
          </span>
          {!isAdmin && roles.map((role) => (
            <Switch
              key={role.id}
              label={role.name}
              checked={roleIds.includes(role.id)}
              onChange={(on) => toggleRole(role.id, on)}
            />
          ))}
        </fieldset>

        {formError && <p className="form-error" role="alert">{formError}</p>}
        <div className="edit-actions">
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={pending}>
            {pending ? 'Saving…' : user ? 'Save' : 'Add user'}
          </button>
        </div>
      </form>

      {user && <UserSignInLinks user={user} />}
      {user && !user.disabled && <SignInLink user={user} />}

      {user && !user.disabled && (
        <section className="drawer-section" aria-label="Disable">
          <h3>Disable</h3>
          <p className="drawer-note">Signs them out everywhere. They can't sign in until you enable them.</p>
          <button className="btn" type="button" onClick={() => setDisabling(true)}>Disable {user.display_name}</button>
        </section>
      )}

      {user && disabling && (
        <ConfirmDialog
          tone="danger"
          title={`Disable ${user.display_name}?`}
          confirmLabel="Disable"
          pendingLabel="Disabling…"
          pending={update.isPending}
          onConfirm={disable}
          onCancel={() => setDisabling(false)}
        >
          <p>{user.display_name} is signed out everywhere and can't sign in until you enable them.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}
