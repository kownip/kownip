import { Icon, type IconProps } from './Icon'

/** A list beside a preview pane: the list and preview view. */
export function ViewSplitIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="4" width="14" height="12" rx="2" />
      <path d="M8 4v12" />
    </Icon>
  )
}
