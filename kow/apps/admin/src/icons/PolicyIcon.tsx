import { Icon, type IconProps } from './Icon'

export function PolicyIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 6h12M4 14h12" />
      <circle cx="8" cy="6" r="1.8" />
      <circle cx="13" cy="14" r="1.8" />
    </Icon>
  )
}
