import { Icon, type IconProps } from './Icon'

/** Two arrows in opposite directions: replace one thing with another (Try another release). */
export function SwapIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 7h11M12 4l3 3-3 3" />
      <path d="M16 13H5M8 10l-3 3 3 3" />
    </Icon>
  )
}
