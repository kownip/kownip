import { Icon, type IconProps } from './Icon'

/** Debug: a beetle seen from above, with antennae, carapace seam and six legs. */
export function BugIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 6.5V5.5a2 2 0 0 1 4 0v1" />
      <path d="M7.3 3.5L8.6 4.8M12.7 3.5l-1.3 1.3" />
      <rect x="6" y="6.5" width="8" height="10" rx="4" />
      <path d="M6.2 10h7.6M10 10v6.5" />
      <path d="M6.2 8.5L3.5 7M13.8 8.5L16.5 7" />
      <path d="M6 11.5H3M14 11.5h3" />
      <path d="M6.4 14.5L3.8 16M13.6 14.5L16.2 16" />
    </Icon>
  )
}
