import { Icon, type IconProps } from './Icon'

export function LogsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 5h12M4 9h12M4 13h7" />
      <path d="m13 14.5 1.5 1.5 3-3.5" />
    </Icon>
  )
}
