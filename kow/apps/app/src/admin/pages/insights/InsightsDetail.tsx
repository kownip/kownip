import { useMemo, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import type { InsightsFilters, InsightsTitleRef } from '../../api/queries/insights'
import { DetailLinksProvider, type DetailLinks } from './detailContext'
import { historyHref } from './historyModel'
import { PersonSheet } from './PersonSheet'
import { TitleSheet } from './TitleSheet'

/** `?title=movie:<id>` as a title, or null for a missing or broken value. */
export function parseTitleParam(value: string | null): Pick<InsightsTitleRef, 'kind' | 'id'> | null {
  const at = value?.indexOf(':') ?? -1
  if (!value || at < 0) return null
  const kind = value.slice(0, at)
  const id = value.slice(at + 1)
  return (kind === 'movie' || kind === 'series') && id ? { kind, id } : null
}

/** Mounts the title and person sheets over a page. The address says which one is open: `?title=movie:<id>`,
    `?title=series:<id>` or `?person=<id>`; opening one by a link pushes a history entry, so Back closes it. Every
    `TitleLink` and `PersonLink` inside `children` opens a sheet here. The sheets use the page's range and filters. */
export function DetailHost({ filters, all, children }: { filters: InsightsFilters; all: boolean; children: ReactNode }) {
  const [params, setParams] = useSearchParams()
  const query = params.toString()
  const links = useMemo<DetailLinks>(() => {
    const to = (change: (next: URLSearchParams) => void) => {
      const next = new URLSearchParams(query)
      change(next)
      return { search: `?${next.toString()}` }
    }
    return {
      title: (ref) => to((n) => { n.set('title', `${ref.kind}:${ref.id}`); n.delete('person') }),
      person: (userId) => to((n) => { n.set('person', userId); n.delete('title') }),
    }
  }, [query])
  const title = parseTitleParam(params.get('title'))
  const person = params.get('person')
  const close = () => setParams((p) => {
    const next = new URLSearchParams(p)
    next.delete('title')
    next.delete('person')
    return next
  }, { replace: true })
  return (
    <DetailLinksProvider value={links}>
      {children}
      {title ? (
        <TitleSheet
          key={`${title.kind}:${title.id}`}
          kind={title.kind}
          id={title.id}
          filters={filters}
          all={all}
          historyTo={historyHref(params, { title })}
          onClose={close}
        />
      ) : person ? (
        <PersonSheet
          key={person}
          userId={person}
          filters={filters}
          all={all}
          historyTo={historyHref(params, { userId: person })}
          onClose={close}
        />
      ) : null}
    </DetailLinksProvider>
  )
}
