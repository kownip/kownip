// A section's pages at phone width: a selector under the title for its pages, and a gear on the title row for its
// settings view. Both come from SECTION_PAGES; a wide screen keeps the title row's toggles and the tab strips. Both replace
// the history entry, so Back (or a swipe back) leaves the section instead of stepping through its pages.
import { SlidersIcon, Tabs, usePhoneLayout } from '@kow/shared'
import { DOWNLOAD_PATH, SECTION_PAGES, whenBuiltin } from './navItems'
import { useBuiltinClientOn } from '../api/queries/downloader'
import { useLocation, useNavigate } from '../router'
import './SectionNav.css'

const isIn = (pathname: string, to: string) => pathname === to || pathname.startsWith(`${to}/`)

/** The settings button at the right end of the title row (phone only), with the same icon as the wide screen's Settings
    button (SlidersIcon). On the settings view it is lit and goes back to the page. */
export function SectionGear({ page }: { page: string }) {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const settings = SECTION_PAGES[page]?.find((p) => p.settings)
  if (!phone || !settings) return null
  const open = isIn(pathname, settings.to)
  return (
    <button type="button" className="icon-btn section-gear" data-material="control" aria-label={settings.label} title={settings.label} aria-pressed={open}
      onClick={() => navigate(open ? page : settings.to, { replace: true })}>
      <SlidersIcon />
    </button>
  )
}

/** The selector of a section's pages under its title (phone only), when the section has more than one. The current page
    is the longest match of the route. */
export function SectionNav({ page }: { page: string }) {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const { pathname } = useLocation()
  // Downloader is a page only while a built-in client is on (or while it is the open page).
  const { on } = useBuiltinClientOn(page === DOWNLOAD_PATH)
  const pages = whenBuiltin((SECTION_PAGES[page] ?? []).filter((p) => !p.settings), on || isIn(pathname, `${page}/downloader`))
  if (!phone || pages.length < 2) return null
  const current = pages.filter((p) => isIn(pathname, p.to)).sort((a, b) => b.to.length - a.to.length)[0]
  return (
    <div className="section-nav">
      <Tabs phoneMenu label={`${pages[0]!.label} pages`} tabs={pages.map((p) => ({ id: p.to, label: p.label, icon: p.icon }))} value={current?.to ?? pages[0]!.to}
        onChange={(to) => navigate(to, { replace: true })} />
    </div>
  )
}

