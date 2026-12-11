import { Icon, type IconProps } from './Icon'

/** Minus: the bar of `AddIcon` alone, for a stepper's Decrease. */
export function MinusIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 10h12" />
    </Icon>
  )
}
