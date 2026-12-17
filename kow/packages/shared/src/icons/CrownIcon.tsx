import { Icon, type IconProps } from './Icon'

/** Crown: the host of a Watch Together room. */
export function CrownIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 14.5 2.5 7 6.5 10 10 5l3.5 5 4-3L17 14.5z" />
      <path d="M4 17h12" />
    </Icon>
  )
}
