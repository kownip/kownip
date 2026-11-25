import type { ReactNode } from 'react'
import './FormSection.css'

/** One section of a form page: a label column (title and a short line about it) beside the content, which is
    usually a `Surface variant="panel"`. Under 1100px the label sits above the content. The label column stays in
    view while the content scrolls, inside its own section only. */
export function FormSection({ title, about, children, id }: { title: string; about: ReactNode; children: ReactNode; id?: string }) {
  return (
    <section className="form-section" aria-labelledby={id}>
      <div className="form-section-intro">
        <h2 id={id}>{title}</h2>
        <p>{about}</p>
      </div>
      <div className="form-section-body">{children}</div>
    </section>
  )
}
