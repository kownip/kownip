import { useLayoutEffect } from 'react'
import { applyPrefs } from './prefs'

/** While the admin portal is on screen: put KOW's saved preferences on `<html>` and mark the page
    `data-app="admin"`, which every admin stylesheet is scoped to. The mark is taken off when the portal
    unmounts, so none of its rules apply to the client's screens. (A layout effect, so it is in place
    before the portal's first paint.) */
export function useAdminRoot() {
  useLayoutEffect(() => {
    applyPrefs()
    const root = document.documentElement
    root.dataset.app = 'admin'
    return () => {
      delete root.dataset.app
    }
  }, [])
}
