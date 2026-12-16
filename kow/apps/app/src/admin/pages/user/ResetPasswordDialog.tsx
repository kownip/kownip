import { useId, useState, type FormEvent } from 'react'
import { Drawer } from '@kow/shared'
import { PASSWORD_MIN, useUpdateUser, type User } from '../../api/queries/users'
import { Field, FormNotice } from '../../components/ModalForm'
import { PASSWORD_HINT, refusalFor, type Refusal } from '../usersModel'
import '../../components/ListPage.css'
import './UserPage.css'

/** One password field for one account. A new password signs the user out everywhere. */
export function ResetPasswordDialog({ user, onClose, onSaved }: {
  user: User
  onClose: () => void
  onSaved: (message: string) => void
}) {
  const update = useUpdateUser()
  const formId = useId()
  const [password, setPassword] = useState('')
  const [refusal, setRefusal] = useState<Refusal>()
  const verb = user.has_password ? 'Reset' : 'Set'

  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (password.length < PASSWORD_MIN) return setRefusal({ field: 'password', text: PASSWORD_HINT })
    setRefusal(undefined)
    update.mutate(
      { id: user.id, patch: { password } },
      {
        onSuccess: (saved) => onSaved(`${verb} the password of ${saved.display_name}.`),
        onError: (error) => setRefusal(refusalFor(error)),
      },
    )
  }

  const fieldError = refusal?.field === 'password' ? refusal.text : undefined
  const formError = refusal && refusal.field !== 'password' ? refusal.text : undefined
  const title = `${verb} password for ${user.display_name}`

  const footer = (
    <>
      {formError && <FormNotice tone="negative">{formError}</FormNotice>}
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId} disabled={update.isPending}>
        {update.isPending ? 'Saving…' : `${verb} password`}
      </button>
    </>
  )

  return (
    <Drawer title={title} variant="modal" className="reset-password-modal" onClose={onClose} footer={footer}>
      <form id={formId} className="mform" onSubmit={submit} aria-label={title}>
        <Field
          wide
          label="New password"
          hint={`A new password signs this user out everywhere.${fieldError ? '' : ` ${PASSWORD_HINT}`}`}
          error={fieldError}
        >
          <input
            type="password"
            value={password}
            onChange={(e) => { setPassword(e.target.value); setRefusal(undefined) }}
            autoComplete="new-password"
            data-autofocus=""
          />
        </Field>
      </form>
    </Drawer>
  )
}
