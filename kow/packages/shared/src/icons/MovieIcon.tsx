import { Icon, type IconProps } from './Icon'

export function MovieIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="4" width="15" height="12" rx="2" />
      <path d="M2.5 7.5h15M6 4v3.5M10 4v3.5M14 4v3.5" />
    </Icon>
  )
}
