import { Icon, type IconProps } from './Icon'

/** Scan: corner brackets around a scan line. Never a magnifier, which the search already uses. */
export function ScanIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 7V4h3M13 4h3v3M16 13v3h-3M7 16H4v-3" />
      <path d="M3.5 10h13" />
    </Icon>
  )
}
