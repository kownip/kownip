import { Icon, type IconProps } from './Icon'

export function DotsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 10h.01M10 10h.01M16 10h.01" strokeWidth="3" strokeLinecap="round" />
    </Icon>
  )
}
