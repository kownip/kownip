import { useState } from 'react'
import { ConfirmDialog, TextInput, useErrorToast, useToast } from '@kow/shared'
import { useActOnRequest, type RequestAction, type TitleRequest } from '../../api/queries/requests'
import { requestTitle } from './requestModel'

/** A request's actions with their toasts: Approve, Search now, and Decline, which first asks for an optional reason
    (moss shows it to the user who asked). Render `dialog` once in the page. `busy` is the request whose action runs. */
export function useRequestActions() {
  const toast = useToast()
  const showError = useErrorToast()
  const act = useActOnRequest()
  const [declining, setDeclining] = useState<TitleRequest>()
  const [reason, setReason] = useState('')
  const run = (r: TitleRequest, action: RequestAction, why?: string) =>
    act.mutate(
      { requestId: r.id, action, reason: why },
      {
        onSuccess: () => {
          if (action === 'decline') setDeclining(undefined)
          toast({ approve: 'Approved the request.', decline: 'Declined the request.', search: 'Search started.' }[action])
        },
        onError: (e) => {
          if (action === 'decline') setDeclining(undefined)
          showError(e, "Couldn't change the request")
        },
      },
    )
  const dialog = declining && (
    <ConfirmDialog
      tone="danger"
      layer="page"
      title="Decline the request?"
      confirmLabel="Decline"
      pendingLabel="Declining…"
      pending={act.isPending}
      onConfirm={() => run(declining, 'decline', reason.trim() || undefined)}
      onCancel={() => setDeclining(undefined)}
    >
      <p>{requestTitle(declining)}</p>
      <div className="confirm-option">
        <label htmlFor="rq-decline-reason">Reason</label>
        <TextInput id="rq-decline-reason" value={reason} maxLength={500} aria-describedby="rq-decline-hint" onChange={(e) => setReason(e.target.value)} />
        <span className="field-hint rq-decline-hint" id="rq-decline-hint">Optional. The user who asked sees it.</span>
      </div>
    </ConfirmDialog>
  )
  return {
    approve: (r: TitleRequest) => run(r, 'approve'),
    decline: (r: TitleRequest) => { setReason(''); setDeclining(r) },
    search: (r: TitleRequest) => run(r, 'search'),
    busy: act.isPending ? act.variables?.requestId : undefined,
    dialog,
  }
}
