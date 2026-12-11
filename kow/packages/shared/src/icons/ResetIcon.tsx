import { Icon, type IconProps } from './Icon'

/** Reset to the default: a circular arrow turning back, open at the top left where the head sits. */
export function ResetIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 10a6 6 0 1 0 1.9-4.4" />
      <path d="M4 4v3.4h3.4" />
    </Icon>
  )
}
