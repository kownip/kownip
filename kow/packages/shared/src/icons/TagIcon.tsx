import { Icon, type IconProps } from './Icon'

/** A tag with a hole: a label put on a release (a custom format). */
export function TagIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5.1 3.5L7.7 3.5Q9.3 3.5 10.43 4.63L15.37 9.57Q16.5 10.7 15.37 11.83L11.83 15.37Q10.7 16.5 9.57 15.37L4.63 10.43Q3.5 9.3 3.5 7.7L3.5 5.1Q3.5 3.5 5.1 3.5z" />
      <circle cx="7" cy="7" r="1.2" />
    </Icon>
  )
}
