import { Icon, type IconProps } from './Icon'

/** Four slightly rounded squares in a grid, the last one filled. Smart feeds, the saved groupings of titles. */
export function CategoriesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="2.75" y="11.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="11.75" width="5.5" height="5.5" rx="1.5" fill="currentColor" />
    </Icon>
  )
}
