import { Icon, type IconProps } from './Icon'

/** Refresh metadata: a circular arrow, open at the top right where the head sits. */
export function RefreshIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M16 10a6 6 0 1 1-1.9-4.4" />
      <path d="M16 4v3.4h-3.4" />
    </Icon>
  )
}
