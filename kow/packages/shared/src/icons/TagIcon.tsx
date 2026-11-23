import { Icon, type IconProps } from './Icon'

/** A tag with a hole: a label put on a release (a custom format). */
export function TagIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 3.5h5.8l7.2 7.2-5.8 5.8-7.2-7.2z" />
      <circle cx="7" cy="7" r="1.2" />
    </Icon>
  )
}
