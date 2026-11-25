import { forwardRef } from 'react'
import {
  Link as RouterLink,
  NavLink as RouterNavLink,
  Navigate as RouterNavigate,
  useLocation as useRouterLocation,
  useNavigate as useRouterNavigate,
  type LinkProps,
  type NavLinkProps,
  type NavigateProps,
  type NavigateOptions,
} from 'react-router'

/** Where the app mounts the admin portal. */
export const ADMIN_BASE = '/admin'

/* Admin pages name their routes without the mount point ('/jobs/7'). These wrappers add it on the way out
   and take it off the location on the way in, so a page does not know where it is mounted. A path for
   the rest of the app (the sign-in page) uses react-router's own Link, Navigate and useNavigate. */

/** A library's page lives in the app (the viewing side), not in the portal: a plain react-router path. */
export const libraryPath = (id: string) => `/library/${id}`
export const AppLink = RouterLink

/** '/jobs' as a path in the app: '/admin/jobs'. */
export const adminPath = (to: string) => (to === '/' ? ADMIN_BASE : `${ADMIN_BASE}${to}`)

/** The path as the admin pages see it: '/admin/jobs' is '/jobs'. */
export function stripAdminBase(pathname: string) {
  if (pathname === ADMIN_BASE) return '/'
  return pathname.startsWith(`${ADMIN_BASE}/`) ? pathname.slice(ADMIN_BASE.length) : pathname
}

export const Link = forwardRef<HTMLAnchorElement, Omit<LinkProps, 'to'> & { to: string }>(
  function Link({ to, ...rest }, ref) {
    return <RouterLink ref={ref} to={adminPath(to)} {...rest} />
  },
)

export const NavLink = forwardRef<HTMLAnchorElement, Omit<NavLinkProps, 'to'> & { to: string }>(
  function NavLink({ to, ...rest }, ref) {
    return <RouterNavLink ref={ref} to={adminPath(to)} {...rest} />
  },
)

export function Navigate({ to, ...rest }: Omit<NavigateProps, 'to'> & { to: string }) {
  return <RouterNavigate to={adminPath(to)} {...rest} />
}

export function useNavigate() {
  const navigate = useRouterNavigate()
  return (to: string, options?: NavigateOptions) => navigate(adminPath(to), options)
}
export type NavigateFunction = ReturnType<typeof useNavigate>

export function useLocation() {
  const location = useRouterLocation()
  return { ...location, pathname: stripAdminBase(location.pathname) }
}
