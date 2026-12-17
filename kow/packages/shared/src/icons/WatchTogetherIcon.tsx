import { Icon, type IconProps } from './Icon'

/** Watch Together: two viewers in front of a playing screen. The screen's bottom edge breaks behind their heads. */
export function WatchTogetherIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.25 10.5h-1A1.25 1.25 0 0 1 2 9.25v-6A1.25 1.25 0 0 1 3.25 2h13.5A1.25 1.25 0 0 1 18 3.25v6a1.25 1.25 0 0 1-1.25 1.25h-1M8.75 10.5h2.5" />
      <path d="M8.75 4.25v3.5l3-1.75z" />
      <circle cx="6.5" cy="12.25" r="2" />
      <circle cx="13.5" cy="12.25" r="2" />
      <path d="M3 18a3.5 3.5 0 0 1 7 0M10 18a3.5 3.5 0 0 1 7 0M2 18h16" />
    </Icon>
  )
}
