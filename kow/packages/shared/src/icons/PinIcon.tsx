import { Icon, type IconProps } from './Icon'

/** A push pin: keeping a library at hand in Browse. */
export function PinIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M7 3.5h6M8 3.5v4.2L5.5 11h9L12 7.7V3.5M10 11v5.5" />
    </Icon>
  )
}
