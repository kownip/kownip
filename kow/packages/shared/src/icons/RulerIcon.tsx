import { Icon, type IconProps } from './Icon'

/** A ruler with tick marks: how big something may be (the size limits). */
export function RulerIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="6.5" width="15" height="7" rx="1.5" />
      <path d="M6 6.5V9M9 6.5v1.5M12 6.5V9M15 6.5v1.5" />
    </Icon>
  )
}
