// "Create room": ask for an optional name, create the room, open it. The room starts with no title: the host's
// next Play sets it (useRoomPlay). It is created from the Watch Together drawer or dropdown and the Watch Together page only.
import { useState } from 'react'
import { AddIcon, ApiError } from '@kow/shared'
import { FieldRow } from './FieldRow'
import { useCreateWatchTogetherRoom } from '../queries/watchTogether'
import { useWatchTogetherSession } from './session'

function problemText(err: unknown): string {
  const code = err instanceof ApiError ? err.code : ''
  if (code === 'user_in_room') return 'You are already in a room. Leave it first.'
  if (code === 'bad_name') return 'That name is not allowed. Use 1 to 40 characters.'
  return 'Could not start the room. Try again.'
}

/** A name field (optional) in place of the two buttons (BrowseActions), with Create room and Cancel. */
export function CreateRoomField({ onCancel }: { onCancel: () => void }) {
  const session = useWatchTogetherSession()
  const create = useCreateWatchTogetherRoom()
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
