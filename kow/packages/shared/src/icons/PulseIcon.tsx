import { Icon, type IconProps } from './Icon'

/** Work that goes on now (Jobs, Activity): a pulse line. */
export function PulseIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 10H6l2.4-6 3.4 12 2.2-6h3.5" />
    </Icon>
  )
}
