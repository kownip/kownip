import type { ComponentType } from 'react'

/** The admin portal is its own chunk (see App.tsx). `loadAdmin` fetches it; once it has, `AdminRoutes` is set and can
    render at once. `React.lazy` cannot: even with the module cached it answers one tick late, so a view transition
    would photograph the loading placeholder instead of the page. */
export let AdminRoutes: ComponentType | undefined

export const loadAdmin = () =>
  import('@kow/admin').then((m) => {
    AdminRoutes = m.AdminRoutes
    return m.AdminRoutes
  })
