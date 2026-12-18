import { createContext, useContext, type ReactNode } from 'react'
import { useNavigate, type To } from 'react-router'
import type { InsightsTitleRef } from '../../api/queries/insights'
import { Link } from '../../router'
import { userPath } from '../user/userTabs'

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

/** A person's name that opens their user page (Users → the person), not a sheet: a name is a way to the person. */
export function PersonLink({ userId, children }: { userId: string; children: ReactNode }) {
  return <Link className="ins-link" to={userPath(userId)}>{children}</Link>
}

/** Opens a person's sheet from a table row; undefined on a page with no sheets. */
export function useOpenPerson(): ((userId: string) => void) | undefined {
  const links = useDetailLinks()
  const navigate = useNavigate()
  return links ? (userId) => void navigate(links.person(userId)) : undefined
}
