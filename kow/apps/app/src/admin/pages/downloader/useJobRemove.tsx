import { useState } from 'react'
import { ApiError, ConfirmDialog, useToast } from '@kow/shared'
import { useRemoveJob, type UsenetJob, type UsenetSnapshot } from '../../api/queries/downloader'

/** Remove a download another app added (`job.outside`), with the question the Downloads page asks. It has no release, so
    there is no blocklist. `ask(job)` opens it; render `dialog`. `client` is the downloader's name. */
export function useJobRemove(usenet: Pick<UsenetSnapshot, 'client_id' | 'mode'>, client: string) {
  const toast = useToast()
  const remove = useRemoveJob(usenet.client_id)
  const [removing, setRemoving] = useState<UsenetJob>()
  const [error, setError] = useState<string>()
  const ask = (job: UsenetJob) => { setError(undefined); setRemoving(job) }
  const confirm = () => {
    if (!removing) return
    remove.mutate(removing.id, {
      onSuccess: () => {
        toast(`Removed ${removing.name}.`)
        setRemoving(undefined)
      },
      onError: (e) => setError(e instanceof ApiError ? e.message : "Couldn't remove the download."),
    })
  }
  const dialog = removing && (
    <ConfirmDialog
      tone="danger"
      layer="page"
      title={`Remove ${removing.name}?`}
      confirmLabel="Remove"
      pendingLabel="Removing…"
      pending={remove.isPending}
      onConfirm={confirm}
      onCancel={() => setRemoving(undefined)}
    >
      <p>Another app added this download. kownip removes it from {client}{usenet.mode === 'download' ? ' and deletes its files' : ''}.</p>
      {error && <p className="form-error" role="alert">{error}</p>}
    </ConfirmDialog>
  )
  return { ask, dialog }
}
