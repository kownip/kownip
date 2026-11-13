import { Icon, type IconProps } from './Icon'

/** Two rows of posters: the shelves view. */
export function ViewShelvesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="3.5" width="3.5" height="5" rx="1" />
      <rect x="8.25" y="3.5" width="3.5" height="5" rx="1" />
      <rect x="13.5" y="3.5" width="3.5" height="5" rx="1" />
      <rect x="3" y="11.5" width="3.5" height="5" rx="1" />
      <rect x="8.25" y="11.5" width="3.5" height="5" rx="1" />
      <rect x="13.5" y="11.5" width="3.5" height="5" rx="1" />
    </Icon>
  )
}
