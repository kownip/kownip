import { useState } from 'react'

/** The page (from 1) of a list that the server cuts into pages. `scope` is what the list is narrowed by: another one
    starts again at page 1. `keepWithin` goes to the last page when the list got shorter than the page it shows; call it
    while rendering, with the count of the newest answer. */
export function usePageNumber(scope: string) {
  const [at, setAt] = useState({ scope, page: 1 })
  const page = at.scope === scope ? at.page : 1
  const go = (next: number) => setAt({ scope, page: next })
  return { page, go, keepWithin: (pages: number) => { if (page > pages) go(pages) } }
}
