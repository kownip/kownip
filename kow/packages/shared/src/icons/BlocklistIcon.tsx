import { Icon, type IconProps } from './Icon'

/** A circle with a slash: not allowed, never grabbed again. */
export function BlocklistIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="10" r="6.5" />
      <path d="M5.4 14.6 14.6 5.4" />
    </Icon>
  )
}
