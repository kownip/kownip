// "Start a Lounge Room": ask for an optional name, create the room, open it. The room starts with no title: the host's
// next Play sets it (useRoomPlay). It is started from the Lounge drawer or dropdown and the Lounge Rooms page only.
import { useId, useState } from 'react'
import { AddIcon, ApiError, ConfirmDialog, TextInput, isCommitEnter } from '@kow/shared'
import { FieldRow } from './FieldRow'
import { useCreateLounge } from './api'
import { useLoungeSession } from './session'

function problemText(err: unknown): string {
  const code = err instanceof ApiError ? err.code : ''
  if (code === 'user_in_room') return 'You are already in a room. Leave it first.'
  if (code === 'bad_name') return 'That name is not allowed. Use 1 to 40 characters.'
  return 'Could not start the room. Try again.'
}

/** The dialog. The room it creates has no title (phase `idle`). */
export function StartLoungeDialog({ onClose }: { onClose: () => void }) {
  const session = useLoungeSession()
  const create = useCreateLounge()
  const [name, setName] = useState('')
  const [problem, setProblem] = useState<string>()
  const field = useId()
  const start = () => {
    const trimmed = name.trim()
    create.mutate(trimmed ? { name: trimmed } : {}, {
      // The room's socket opens; the host's next Play gives it a title.
      onSuccess: (room) => { session.enter({ id: room.id }); onClose() },
      onError: (err) => setProblem(problemText(err)),
    })
  }
  return (
    <ConfirmDialog layer="page" title="Start a Lounge Room" confirmLabel="Start room" pending={create.isPending} pendingLabel="Starting…" onCancel={onClose} onConfirm={start}>
      <label htmlFor={field} className="lg-start-label">Name (optional)</label>
      <TextInput id={field} className="lg-start-input" value={name} maxLength={40} placeholder="Picked for you if empty" autoComplete="off"
        onChange={(e) => { setName(e.target.value); setProblem(undefined) }} onKeyDown={(e) => { if (isCommitEnter(e)) { e.preventDefault(); start() } }} />
      {problem && <p className="lg-start-problem" role="alert">{problem}</p>}
    </ConfirmDialog>
  )
}

/** The popover's version: a name field (optional) in place of the two buttons, with Create room and Cancel. */
export function CreateRoomField({ onCancel }: { onCancel: () => void }) {
  const session = useLoungeSession()
  const create = useCreateLounge()
  const [name, setName] = useState('')
  const [problem, setProblem] = useState<string>()
  const start = () => {
    const trimmed = name.trim()
    create.mutate(trimmed ? { name: trimmed } : {}, {
      onSuccess: (room) => session.enter({ id: room.id }),
      onError: (err) => setProblem(problemText(err)),
    })
  }
  return (
    <FieldRow from="create" label="Room name (optional)" placeholder="Room name (optional)" maxLength={40} value={name}
      onChange={(v) => { setName(v); setProblem(undefined) }} canSubmit={!create.isPending} submitLabel="Create room" icon={<AddIcon />}
      onSubmit={start} onCancel={onCancel} problem={problem} />
  )
}
