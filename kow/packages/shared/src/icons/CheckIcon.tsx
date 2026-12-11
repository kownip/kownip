import { Icon, type IconProps } from './Icon'

/** A tick: marked as watched. */
export function CheckIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.5 10.5l3.5 3.5 7.5-8" />
    </Icon>
  )
}
