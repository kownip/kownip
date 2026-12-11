import { Icon, type IconProps } from './Icon'

export function InfoIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="10" r="7" />
      <path d="M10 9v4.5" />
      <path d="M10 6.6v.01" />
    </Icon>
  )
}
