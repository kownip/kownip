// "Start a Lounge Room" on a title's page: ask for an optional name, create the room, open it.
import { useId, useState } from 'react'
import { ApiError, ConfirmDialog, HeroButton, LoungeIcon, TextInput, isCommitEnter } from '@kow/shared'
import { useCreateLounge } from './api'
import { useLoungeSession } from './session'

function problemText(err: unknown): string {
  const code = err instanceof ApiError ? err.code : ''
  if (code === 'user_in_room') return 'You are already in a room. Leave it first.'
  if (code === 'bad_name') return 'That name is not allowed. Use 1 to 40 characters.'
  if (code === 'no_file') return 'This title has no file to play.'
  if (code === 'not_found') return 'This title is not available.'
  return 'Could not start the room. Try again.'
}

export function StartLoungeButton({ itemId }: { itemId: string }) {
  const session = useLoungeSession()
  const create = useCreateLounge()
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [problem, setProblem] = useState<string>()
  const field = useId()
  const close = () => { setOpen(false); setProblem(undefined); create.reset() }
  const start = () => {
    const trimmed = name.trim()
    create.mutate({ item_id: itemId, ...(trimmed ? { name: trimmed } : {}) }, {
      // The room's socket opens and the player follows it (LoungeBridge).
      onSuccess: (room) => { session.enter({ id: room.id }); close(); setName('') },
      onError: (err) => setProblem(problemText(err)),
    })
  }
  return (
    <>
      <HeroButton aria-label="Start a Lounge Room" title="Start a Lounge Room" aria-haspopup="dialog" onClick={() => setOpen(true)}>
        <LoungeIcon /><span className="td-lbl">Start a Lounge Room</span>
      </HeroButton>
      {open && (
        <ConfirmDialog layer="page" title="Start a Lounge Room" confirmLabel="Start room" pending={create.isPending} pendingLabel="Starting…" onCancel={close} onConfirm={start}>
          <label htmlFor={field} className="lg-start-label">Name (optional)</label>
          <TextInput id={field} className="lg-start-input" value={name} maxLength={40} placeholder="Moss picks a name" autoComplete="off"
            onChange={(e) => { setName(e.target.value); setProblem(undefined) }} onKeyDown={(e) => { if (isCommitEnter(e)) { e.preventDefault(); start() } }} />
          {problem && <p className="lg-start-problem" role="alert">{problem}</p>}
        </ConfirmDialog>
      )}
    </>
  )
}
