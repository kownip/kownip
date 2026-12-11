import { Icon, type IconProps } from './Icon'

export function HelpIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="10" r="7" />
      <path d="M7.9 8.1a2.2 2.2 0 1 1 3.4 1.8c-.8.5-1.3 1-1.3 1.9" />
      <path d="M10 13.9v.01" />
    </Icon>
  )
}
