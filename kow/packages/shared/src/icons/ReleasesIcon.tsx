import { Icon, type IconProps } from './Icon'

/** A clapperboard: a film or an episode, as a release of it. */
export function ReleasesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="8.5" width="14" height="8.5" rx="1.5" />
      <path d="M3.4 8.2 3 6.6q-.2-.9.7-1.1l11.4-2.6q.9-.2 1.1.7l.4 1.6z" />
      <path d="M7 5.6 8.4 7.4M11 4.7l1.4 1.8" />
    </Icon>
  )
}
