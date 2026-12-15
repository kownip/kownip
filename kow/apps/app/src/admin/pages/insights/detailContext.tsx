import { createContext, useContext, type ReactNode } from 'react'
import { Link as RouterLink, useNavigate, type To } from 'react-router'
import type { InsightsTitleRef } from '../../api/queries/insights'

/** Where a title or a person opens its detail sheet: the same page, with `?title=<kind>:<id>` or `?person=<id>` in the
    address (the other filters stay). A page that mounts the sheets (`DetailHost`) provides these; on a page that does
    not (the Dashboard) there are none, and a title links to its page in the app. */
export interface DetailLinks {
  title: (ref: Pick<InsightsTitleRef, 'kind' | 'id'>) => To
  person: (userId: string) => To
}

const Links = createContext<DetailLinks | null>(null)
export const DetailLinksProvider = Links.Provider
export const useDetailLinks = () => useContext(Links)

/** A person's name that opens their detail sheet. Outside a page with sheets it is plain text. */
export function PersonLink({ userId, children }: { userId: string; children: ReactNode }) {
  const links = useDetailLinks()
  if (!links) return <>{children}</>
  return <RouterLink className="ins-link" to={links.person(userId)}>{children}</RouterLink>
}

/** Opens a person's sheet from a table row; undefined on a page with no sheets. */
export function useOpenPerson(): ((userId: string) => void) | undefined {
  const links = useDetailLinks()
  const navigate = useNavigate()
  return links ? (userId) => void navigate(links.person(userId)) : undefined
}
