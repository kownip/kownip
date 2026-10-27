import type { ReactNode } from 'react'

const NAV_ICONS = {
  dashboard: <path d="M3 3h5v7H3zM12 3h5v4h-5zM12 10h5v7h-5zM3 13h5v4H3z" />,
  libraries: <path d="M3 5.5A1.5 1.5 0 0 1 4.5 4H8l1.5 2H15.5A1.5 1.5 0 0 1 17 7.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z" />,
  inspector: (
    <>
      <path d="M5 2.5h6l4 4V16a1.5 1.5 0 0 1-1.5 1.5h-8.5A1.5 1.5 0 0 1 3.5 16V4A1.5 1.5 0 0 1 5 2.5z" />
      <path d="M10.5 2.5V7H15" />
    </>
  ),
  policy: (
    <>
      <path d="M4 6h12M4 14h12" />
      <circle cx="8" cy="6" r="1.8" />
      <circle cx="13" cy="14" r="1.8" />
    </>
  ),
  acquisition: <path d="M10 3v10M6 9.5l4 4 4-4M4 16.5h12" />,
  logs: (
    <>
      <path d="M4 5h12M4 9h12M4 13h7" />
      <path d="m13 14.5 1.5 1.5 3-3.5" />
    </>
  ),
  apidocs: <path d="m7.5 6.5-4 3.5 4 3.5M12.5 6.5l4 3.5-4 3.5M11 4.5 9 15.5" />,
  users: (
    <>
      <circle cx="10" cy="7" r="3" />
      <path d="M4 16.5c.7-3 3-4.5 6-4.5s5.3 1.5 6 4.5" />
    </>
  ),
} satisfies Record<string, ReactNode>

export type NavIconName = keyof typeof NAV_ICONS

export function NavIcon({ name }: { name: NavIconName }) {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      {NAV_ICONS[name]}
    </svg>
  )
}

export function MenuIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13" />
    </svg>
  )
}

export function SearchIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <circle cx="9" cy="9" r="5.5" />
      <path d="m13.2 13.2 3.3 3.3" />
    </svg>
  )
}

export function GearIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M3 6h6M13 6h4M3 14h4M11 14h6" />
      <circle cx="11" cy="6" r="2" />
      <circle cx="9" cy="14" r="2" />
    </svg>
  )
}

export function DotsIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M4 10h.01M10 10h.01M16 10h.01" strokeWidth="3" strokeLinecap="round" />
    </svg>
  )
}

export function CloseIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="m5 5 10 10M15 5 5 15" />
    </svg>
  )
}

export function ChevronIcon() {
  return (
    <svg className="chevron" viewBox="0 0 12 12" aria-hidden="true">
      <path d="m3 4.5 3 3 3-3" />
    </svg>
  )
}

export function KowMark() {
  return (
    <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="square" aria-hidden="true">
      <path d="M6 4v16M18 4 8.5 12.5M11.5 10.5 18 20" />
    </svg>
  )
}
