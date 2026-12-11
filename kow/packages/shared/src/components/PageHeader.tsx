import type { ReactNode } from 'react'
import { usePhoneLayout } from '../hooks/usePhoneLayout'
import './PageHeader.css'

/** A page's lead line: `lead` on a wide screen, `summary` (one short sentence) on a phone. With no summary, the lead
    shows at every width. */
export function PageHeaderLead({ lead, summary, className }: { lead?: ReactNode; summary?: string; className?: string }) {
  const phone = usePhoneLayout()
  const text = phone && summary ? summary : (lead ?? summary)
  if (!text) return null
  return <p className={className ? `kow-page-lead ${className}` : 'kow-page-lead'}>{text}</p>
}

/** The head of a page: the title row and the lead line under it. It draws no box of its own, so the parts sit directly
    in the page (the admin portal's `.page-head` grid places them).
    - `actions` sit at the right of the title.
    - `children` sit at the right of the lead on a wide screen, and move to the title row on a phone, before
      `phoneActions` (controls the phone shows only there, such as a section's settings button). */
export function PageHeader({ title, lead, summary, actions, phoneActions, children }: {
  title: ReactNode
  lead?: ReactNode
  summary?: string
  actions?: ReactNode
  phoneActions?: ReactNode
  children?: ReactNode
}) {
  const phone = usePhoneLayout()
  const line = <PageHeaderLead lead={lead} summary={summary} />
  return (
    <>
      <div className="kow-page-title">
        <h1>{title}</h1>
        {actions}
        {phone && children}
        {phone && phoneActions}
      </div>
      {children && !phone ? <div className="kow-page-leadrow">{line}{children}</div> : line}
    </>
  )
}
