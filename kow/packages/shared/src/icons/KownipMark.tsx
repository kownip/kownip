import { useId } from 'react'
import type { SVGProps } from 'react'

// The kownip mark alone: the chevron and the glass bar from KownipLogo, with no name. The paths are the mark group of
// KownipLogo (design/branding/export_react.py), moved to start at 0,0. Keep the two in step if the logo changes.

/** The mark with no name. Used in the sign-in tile. */
export function KownipMark(props: SVGProps<SVGSVGElement>) {
  const uid = useId().replace(/:/g, '')
  const chev = `${uid}-chev`
  const edge = `${uid}-edge`
  return (
    <svg viewBox="0 0 74 85.5" role="img" aria-label="kownip" {...props}>
      <defs>
        <linearGradient id={chev} gradientUnits="userSpaceOnUse" x1="-3.75" y1="0.75" x2="50.25" y2="84.75">
          <stop offset="0" style={{ stopColor: 'var(--logo-1)' }} />
          <stop offset=".5" style={{ stopColor: 'var(--logo-2)' }} />
          <stop offset="1" style={{ stopColor: 'var(--logo-3)' }} />
        </linearGradient>
        <linearGradient id={edge} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="currentColor" stopOpacity=".75" />
          <stop offset=".5" stopColor="currentColor" stopOpacity=".1" />
          <stop offset="1" stopColor="currentColor" stopOpacity=".2" />
        </linearGradient>
      </defs>
      <path d="M9 11L40.75 42.75L9 74.5" fill="none" stroke={`url(#${chev})`} strokeWidth="18" strokeLinecap="round" strokeLinejoin="round" />
      <rect x="57.25" y="0.75" width="16" height="84" rx="8" fill="currentColor" fillOpacity=".16" stroke={`url(#${edge})`} strokeWidth="1.5" />
    </svg>
  )
}
