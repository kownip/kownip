import { Icon, type IconProps } from './Icon'

/** A list: a ringed bullet and a line, three times. The table's view settings. Not `SlidersIcon`, which opens the
    Library's own settings. */
export function GearIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 4h9.5M8 10h9.5M8 16h9.5" />
      <circle cx="3.8" cy="4" r="1.5" />
      <circle cx="3.8" cy="10" r="1.5" />
      <circle cx="3.8" cy="16" r="1.5" />
      <circle cx="3.8" cy="4" r="0.5" fill="currentColor" />
      <circle cx="3.8" cy="10" r="0.5" fill="currentColor" />
      <circle cx="3.8" cy="16" r="0.5" fill="currentColor" />
    </Icon>
  )
}
