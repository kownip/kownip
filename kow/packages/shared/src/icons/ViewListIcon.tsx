import { Icon, type IconProps } from './Icon'

/** Rows with a marker each: the list view. */
export function ViewListIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 5.5h9M8 10h9M8 14.5h9" />
      <rect x="3" y="4.5" width="2" height="2" rx="0.5" />
      <rect x="3" y="9" width="2" height="2" rx="0.5" />
      <rect x="3" y="13.5" width="2" height="2" rx="0.5" />
    </Icon>
  )
}
