import { Icon, type IconProps } from './Icon'

export function SeriesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="3.5" width="15" height="10.5" rx="2" />
      <path d="M10 14v3.5M6.5 17.5h7" />
    </Icon>
  )
}
