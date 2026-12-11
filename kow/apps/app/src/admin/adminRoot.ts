import { useLayoutEffect } from 'react'

/** While the admin portal is on screen: mark the page
    `data-app="admin"`, which every admin stylesheet is scoped to. The mark is taken off when the portal
    unmounts, so none of its rules apply to the client's screens. (A layout effect, so it is in place
    before the portal's first paint.) */
export function useAdminRoot() {
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.app = 'admin'
    return () => {
      delete root.dataset.app
    }
  }, [])
}
