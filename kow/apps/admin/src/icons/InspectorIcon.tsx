import { Icon, type IconProps } from './Icon'

export function InspectorIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5 2.5h6l4 4V16a1.5 1.5 0 0 1-1.5 1.5h-8.5A1.5 1.5 0 0 1 3.5 16V4A1.5 1.5 0 0 1 5 2.5z" />
      <path d="M10.5 2.5V7H15" />
    </Icon>
  )
}
