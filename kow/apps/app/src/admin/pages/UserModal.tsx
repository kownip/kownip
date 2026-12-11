import { useId, useState, type FormEvent } from 'react'
import { ConfirmDialog, Drawer, ErrorPanel, SkeletonBar } from '@kow/shared'
import { useLibraries } from '../api/queries/libraries'
import { PASSWORD_MIN, USERNAME_RULE, useCreateUser, useUpdateUser, type User } from '../api/queries/users'
import { Field, FormGroup, FormNotice, FormSections, ToggleList, ToggleRow, type FormSection } from '../components/ModalForm'
import { SignInLink } from './SignInLink'
import { UserSignInLinks } from './UserSignInLinks'
import { PASSWORD_HINT, USERNAME_HINT, refusalFor, type FieldName, type Refusal } from './usersModel'
import '../components/ListPage.css'

interface UserModalProps {
  /** The person being edited; omit to add one. */
  user?: User
  /** Land in the password field, for "Reset password" from the row menu. */
  focus?: 'password'
  onClose: () => void
  onSaved: (message: string) => void
}

function sameIds(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false
  const set = new Set(a)
  return b.every((id) => set.has(id))
}

/** Add or edit a user in a modal dialog with a side rail separating Account, Library access and Sign-in. */
export function UserModal({ user, focus, onClose, onSaved }: UserModalProps) {
  const create = useCreateUser()
  const update = useUpdateUser()
  const librariesQ = useLibraries()
  const formId = useId()
  const accountId = `${formId}-account`
  const librariesId = `${formId}-libraries`
  const signinId = `${formId}-signin`

  const [section, setSection] = useState(accountId)
  const [username, setUsername] = useState(user?.username ?? '')
  const [displayName, setDisplayName] = useState(user?.display_name ?? '')
  const [password, setPassword] = useState('')
  const [isAdmin, setIsAdmin] = useState(user?.is_admin ?? false)
  const [libraryIds, setLibraryIds] = useState<string[]>(user?.library_ids ?? [])
  const [refusal, setRefusal] = useState<Refusal>()
  const [disabling, setDisabling] = useState(false)
  const pending = create.isPending || update.isPending

  const libraries = librariesQ.data?.items ?? []

  const showRefusal = (next: Refusal) => {
    setRefusal(next)
    if (next.field) setSection(accountId)
  }
  const fail = (error: unknown) => showRefusal(refusalFor(error))
  const edit = () => setRefusal(undefined)

  const toggleLibrary = (id: string, on: boolean) => {
    setLibraryIds((current) => (on ? (current.includes(id) ? current : [...current, id]) : current.filter((x) => x !== id)))
    edit()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const name = displayName.trim()
    if (!user && !USERNAME_RULE.test(username)) return showRefusal({ field: 'username', text: USERNAME_HINT })
    if (!name) return showRefusal({ field: 'display_name', text: 'Type a display name.' })
    const wantsPassword = !user || password !== ''
    if (wantsPassword && password.length < PASSWORD_MIN) return showRefusal({ field: 'password', text: PASSWORD_HINT })
    setRefusal(undefined)

    if (!user) {
      create.mutate(
        {
          username,
          display_name: name,
          password,
          is_admin: isAdmin,
          library_ids: isAdmin ? [] : libraryIds,
        },
        { onSuccess: (made) => onSaved(`Added ${made.display_name}.`), onError: fail },
      )
      return
    }

    const librariesChanged = !isAdmin && !sameIds(libraryIds, user.library_ids)
    update.mutate(
      {
        id: user.id,
        patch: {
          display_name: name,
          is_admin: isAdmin,
          ...(password ? { password } : {}),
          ...(librariesChanged ? { library_ids: libraryIds } : {}),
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
  const formError = refusal && !refusal.field ? refusal.text : undefined
  const title = user ? `Edit ${user.display_name}` : 'Add user'
  const description = user ? `@${user.username}${user.disabled ? ' · Disabled' : ''}` : undefined

  const sections: FormSection[] = [
    {
      id: accountId,
      title: 'Account',
      invalid: !!refusal?.field,
      content: (
        <>
          <FormGroup title="Account">
            <Field label="Username" hint={user ? 'The username cannot change.' : USERNAME_HINT} error={fieldError('username')}>
              <input
                value={username}
                onChange={(e) => { setUsername(e.target.value.toLowerCase()); edit() }}
                readOnly={!!user}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                data-autofocus={user ? undefined : ''}
              />
            </Field>
            <Field label="Display name" error={fieldError('display_name')}>
              <input
                value={displayName}
                onChange={(e) => { setDisplayName(e.target.value); edit() }}
                maxLength={100}
                autoComplete="off"
                data-autofocus={user && !focus ? '' : undefined}
              />
            </Field>
            <Field
              wide
              label={user ? 'New password' : 'Password'}
              hint={user ? `Leave blank to keep it. A new password signs this user out everywhere. ${PASSWORD_HINT}` : PASSWORD_HINT}
              error={fieldError('password')}
            >
              <input
                type="password"
                value={password}
                onChange={(e) => { setPassword(e.target.value); edit() }}
                autoComplete="new-password"
                data-autofocus={focus === 'password' ? '' : undefined}
              />
            </Field>
          </FormGroup>

          <FormGroup title="Permissions" columns={1}>
            <ToggleList>
              <ToggleRow
                label="Admin"
                hint="Admins view all libraries and manage users."
                checked={isAdmin}
                onChange={(on) => { setIsAdmin(on); edit() }}
              />
            </ToggleList>
          </FormGroup>
        </>
      ),
    },
    {
      id: librariesId,
      title: 'Library access',
      content: (
        <FormGroup title="Library access" columns={1} lead="Choose which libraries this user can view.">
          {isAdmin ? (
            <FormNotice tone="positive">
              Admins view all libraries. Turn off Admin in Account to choose specific libraries.
            </FormNotice>
          ) : librariesQ.isPending ? (
            <div className="mform-toggles user-lib-skeleton" aria-label="Loading libraries">
              <div className="user-lib-skeleton-row"><SkeletonBar width={160} /></div>
              <div className="user-lib-skeleton-row"><SkeletonBar width={120} /></div>
              <div className="user-lib-skeleton-row"><SkeletonBar width={140} /></div>
            </div>
          ) : librariesQ.isError && !librariesQ.data ? (
            <ErrorPanel error={librariesQ.error} title="Could not load libraries" onRetry={() => void librariesQ.refetch()} />
          ) : libraries.length === 0 ? (
            <FormNotice tone="warning">No libraries exist yet. Add one on the Libraries page.</FormNotice>
          ) : (
            <>
              <div className="user-lib-bar">
                <span className="user-lib-count">
                  {libraryIds.length} of {libraries.length} allowed
                </span>
                <div className="user-lib-actions">
                  <button
                    type="button"
                    className="btn"
                    disabled={libraryIds.length === libraries.length}
                    onClick={() => { setLibraryIds(libraries.map((l) => l.id)); edit() }}
                  >
                    Allow all
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={libraryIds.length === 0}
                    onClick={() => { setLibraryIds([]); edit() }}
                  >
                    Clear
                  </button>
                </div>
              </div>
              {libraryIds.length === 0 && (
                <FormNotice tone="warning">
                  No libraries selected. This user sees nothing until you allow a library.
                </FormNotice>
              )}
              <ToggleList>
                {libraries.map((lib) => (
                  <ToggleRow
                    key={lib.id}
                    label={lib.name}
                    hint={lib.kind === 'shows' ? 'Series' : 'Movies'}
                    checked={libraryIds.includes(lib.id)}
                    onChange={(on) => toggleLibrary(lib.id, on)}
                  />
                ))}
              </ToggleList>
            </>
          )}
        </FormGroup>
      ),
    },
    ...(user
      ? [
          {
            id: signinId,
            title: 'Sign-in',
            content: (
              <div className="user-signin-stack">
                {user.disabled ? (
                  <FormNotice tone="warning">This account is disabled. Enable it to create a sign-in link.</FormNotice>
                ) : (
                  <SignInLink user={user} />
                )}
                <UserSignInLinks user={user} />
              </div>
            ),
          } satisfies FormSection,
        ]
      : []),
  ]

  const footer = (
    <>
      {formError && <FormNotice tone="negative">{formError}</FormNotice>}
      {user && !user.disabled && (
        <button className="btn danger drawer-foot-start" type="button" onClick={() => setDisabling(true)}>
          Disable
        </button>
      )}
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId} disabled={pending}>
        {pending ? 'Saving…' : user ? 'Save' : 'Add user'}
      </button>
    </>
  )

  return (
    <Drawer title={title} description={description} variant="modal" className="user-modal" onClose={onClose} footer={footer}>
      <form id={formId} className="mform" onSubmit={submit} aria-label={title}>
        <FormSections label="User settings" sections={sections} value={section} onChange={setSection} />
      </form>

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
          <p>{user.display_name} is signed out everywhere and cannot sign in until you enable them.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}
