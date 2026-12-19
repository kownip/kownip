import { ApiError, ConfirmDialog } from '@kow/shared'
import type { ClientDependents, DependentsChoice } from '../api/queries/downloadClients'

type Protocol = 'usenet' | 'torrent'

/** The action that would take the source away: deleting the client, or saving a new provider for it. */
export type DependentsAction = 'delete' | 'save'

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`

/** "3 episodes and 1 film stream from Usenet." Counts titles; a file with no title counts as a file. A Usenet file
    names no provider: any of them serves it, so nothing counts while one is left. A torrent file streams from the
    client itself. */
export function dependentsLine(counts: ClientDependents, protocol: Protocol): string {
  const from = protocol === 'torrent' ? 'this client' : 'Usenet'
  const parts = [
    ...(counts.episodes > 0 ? [plural(counts.episodes, 'episode', 'episodes')] : []),
    ...(counts.movies > 0 ? [plural(counts.movies, 'movie', 'movies')] : []),
  ]
  const total = counts.episodes + counts.movies
  if (parts.length === 0) return `${plural(counts.files, 'file streams', 'files stream')} from ${from}.`
  return `${parts.join(' and ')} ${total === 1 ? 'streams' : 'stream'} from ${from}.`
}

/** The counts in a 409 `client_has_dependents`, else undefined. */
export function dependentsOf(error: unknown): ClientDependents | undefined {
  if (!(error instanceof ApiError) || error.code !== 'client_has_dependents') return undefined
  const d = (error.details ?? {}) as Partial<Record<keyof ClientDependents, unknown>>
  const n = (v: unknown) => (typeof v === 'number' && v > 0 ? v : 0)
  return { files: n(d.files), episodes: n(d.episodes), movies: n(d.movies), open_grabs: n(d.open_grabs) }
}

/** The `dependents` value to send once the person confirms. With no files to choose for, open downloads still need
    a value; `keep` changes nothing for them. */
export function choiceFor(counts: ClientDependents, picked?: DependentsChoice): DependentsChoice | undefined {
  if (counts.files > 0) return picked
  return counts.open_grabs > 0 ? 'keep' : undefined
}

interface ClientDependentsDialogProps {
  action: DependentsAction
  name: string
  /** The client's protocol: it names what must come back for kept files to play. */
  protocol: Protocol
  counts: ClientDependents
  pending: boolean
  /** The `dependents` choice; undefined when nothing streams from the client. */
  onChoose: (choice: DependentsChoice | undefined) => void
  onCancel: () => void
}

/** The confirm for deleting a download client, or saving a change that takes its source away. When library files
    stream from the client, it says how many and asks to keep them (they cannot play until the source is back) or to
    download them again. With no files, a delete is a plain confirm. Enter keeps the files: it never removes them. */
export function ClientDependentsDialog({ action, name, protocol, counts, pending, onChoose, onCancel }: ClientDependentsDialogProps) {
  const files = counts.files > 0
  const verb = action === 'delete' ? 'Delete' : 'Save'
  const back = protocol === 'torrent' ? 'a torrent client is back' : 'a Usenet provider is back'
  const grabs = counts.open_grabs > 0
    ? `${plural(counts.open_grabs, 'download in this client is', 'downloads in this client are')} not finished.${action === 'delete' ? ` ${counts.open_grabs === 1 ? 'It stays' : 'They stay'} in the queue with no client.` : ''}`
    : undefined
  return (
    <ConfirmDialog
      tone={files || action === 'save' ? 'default' : 'danger'}
      layer="page"
      title={action === 'delete' ? `Delete ${name}?` : `Save ${name}?`}
      confirmLabel={files ? 'Keep' : verb}
      pendingLabel={action === 'delete' ? 'Deleting…' : 'Saving…'}
      pending={pending}
      onConfirm={() => onChoose(choiceFor(counts, 'keep'))}
      onCancel={onCancel}
      actions={files && (
        <button type="button" className="btn danger" disabled={pending} onClick={() => onChoose('redownload')}>Re-download</button>
      )}
    >
      {action === 'delete'
        ? <p>kownip stops sending releases to it. Nothing is removed from the client.</p>
        : <p>{protocol === 'torrent' ? 'After this change, this client no longer gives kownip the source of some library files.' : 'After this change, kownip has no Usenet provider left.'}</p>}
      {files && action === 'delete' && protocol === 'usenet' && <p>It is the last client with a Usenet provider.</p>}
      {files && <p className="client-dependents-count">{dependentsLine(counts, protocol)}</p>}
      {grabs && <p className="client-dependents-count">{grabs}</p>}
      {files && (
        <ul className="client-dependents-choices">
          <li><strong>Keep:</strong> the files stay in the library, unavailable until {back}.</li>
          <li><strong>Re-download:</strong> kownip removes the files and searches for them again.</li>
        </ul>
      )}
    </ConfirmDialog>
  )
}
