import { Icon, type IconProps } from './Icon'

export function EyeIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M1.5 11.5a8.8 8.8 0 0 1 17 0" />
      <circle cx="10" cy="11" r="3.3" />
    </Icon>
  )
}
