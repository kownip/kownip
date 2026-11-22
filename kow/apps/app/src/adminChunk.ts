import type { ComponentType } from 'react'
import { reloadForNewBuild } from './staleBuild'

/** The admin portal is its own chunk (see App.tsx). `loadAdmin` fetches it; once it has, `AdminRoutes` is set and can
    render at once. `React.lazy` cannot: even with the module cached it answers one tick late, so a view transition
    would photograph the loading placeholder instead of the page. A failed import is most often a tab from before an
    upgrade, so it reloads once (see staleBuild.ts) and the error goes on to the error boundary. */
export let AdminRoutes: ComponentType | undefined

export const loadAdmin = () =>
  import('@kow/admin').then(
    (m) => {
      AdminRoutes = m.AdminRoutes
      return m.AdminRoutes
    },
    (error: unknown) => {
      reloadForNewBuild()
      throw error
    },
  )
