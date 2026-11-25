import type { ReactNode } from 'react'

/** One part of a page: a heading over its content, parted from the next by a hairline. Nothing is boxed or glass;
    the page is one calm surface, and only logs sit in an inset well. Styled under `.job-page` (see JobPage.css). */
export function PageSection({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="job-section" aria-label={title}>
      <h2>{title}</h2>
      {children}
    </section>
  )
}
