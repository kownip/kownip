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
  jobs: (
    <>
      <path d="M3.5 5h13M3.5 10h7M3.5 15h5" />
      <path d="m13.4 12.6 3.4 2.4-3.4 2.4z" />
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
  more: (
    <>
      <circle cx="4.5" cy="10" r="1.1" />
      <circle cx="10" cy="10" r="1.1" />
      <circle cx="15.5" cy="10" r="1.1" />
    </>
  ),
  settings: (
    <>
      <circle cx="10" cy="10" r="2.6" />
      <path d="M9.08 4.17L9.23 2.44L10.77 2.44L10.92 4.17L13.47 5.23L14.80 4.11L15.89 5.20L14.77 6.53L15.83 9.08L17.56 9.23L17.56 10.77L15.83 10.92L14.77 13.47L15.89 14.80L14.80 15.89L13.47 14.77L10.92 15.83L10.77 17.56L9.23 17.56L9.08 15.83L6.53 14.77L5.20 15.89L4.11 14.80L5.23 13.47L4.17 10.92L2.44 10.77L2.44 9.23L4.17 9.08L5.23 6.53L4.11 5.20L5.20 4.11L6.53 5.23z" />
    </>
  ),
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

export function ChevronIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="m8 5 5 5-5 5" />
    </svg>
  )
}

export function BackIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="m12 5-5 5 5 5" />
    </svg>
  )
}

export function HomeIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M3.5 9 10 3.5 16.5 9v7a1 1 0 0 1-1 1h-3.5v-4.5h-4V17H4.5a1 1 0 0 1-1-1z" />
    </svg>
  )
}

/** A padlock for the rail's lock: closed while the rail is pinned open, its shackle lifted while the rail may
 *  collapse. The body stays still; Sidebar.css moves the shackle (and its class), so the control never shifts. */
export function LockIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <rect x="5" y="9" width="10" height="8" rx="2" />
      <g className="shackle">
        <path d="M7.5 9V7.5a2.5 2.5 0 0 1 5 0V9" />
      </g>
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

export function FilterIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M3 5h14l-5.5 6.5V16l-3 2v-7.5z" />
    </svg>
  )
}

/** Add: a plain plus. The stroke set's one stroke weight, round caps. */
export function AddIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M10 4v12M4 10h12" />
    </svg>
  )
}

/** Select all: a rounded square with a check, and behind it a second square of the same size and the
 *  same corner radius, stepped up and to the right. Only the part of the back square the front one
 *  does not cover is drawn: its top edge and right edge, plus its top-left and bottom-right
 *  corners, which run into the front square's outline so the two read as equal boxes.
 *  The sheets never overlap, so there is nothing to mask. The stroke is the set's own 1.5 with round
 *  caps and joins, so it sits with the other toolbar icons. */
export function SelectAllIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M4.4 6.6V6A1.8 1.8 0 0 1 6.2 4.2H14.6A1.8 1.8 0 0 1 16.4 6V13.8A1.8 1.8 0 0 1 14.6 15.6H14" />
      <rect x="2" y="6.6" width="12" height="11.4" rx="1.8" />
      <path d="m5.2 12.4 2.3 2.4 4-5.2" />
    </svg>
  )
}

/** Select mode: one rounded square with a check, the front box of the select-all icon on its own, so the
 *  two read as a family and as different things (one box: choose rows; two boxes: choose them all). */
export function SelectModeIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <rect x="3.5" y="3.5" width="13" height="13" rx="1.8" />
      <path d="m7 10.2 2.2 2.3 3.9-5" />
    </svg>
  )
}

/** Scan: corner brackets around a scan line. Never a magnifier, which the search already uses. */
export function ScanIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M4 7V4h3M13 4h3v3M16 13v3h-3M7 16H4v-3" />
      <path d="M3.5 10h13" />
    </svg>
  )
}

/** Refresh metadata: a circular arrow, open at the top right where the head sits. */
export function RefreshIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M16 10a6 6 0 1 1-1.9-4.4" />
      <path d="M16 4v3.4h-3.4" />
    </svg>
  )
}

/** Cancel a running job: a stop square. */
export function StopIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <rect x="5" y="5" width="10" height="10" rx="1.8" />
    </svg>
  )
}

/** Remove: a bin with a lid and two ribs. */
export function TrashIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M4 6h12M8 6V3.8h4V6" />
      <path d="m6.4 6 .7 10.2h5.8L13.6 6" />
      <path d="M8.6 8.8v4.6M11.4 8.8v4.6" />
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
