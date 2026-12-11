import { Icon, type IconProps } from './Icon'

/** A rosette with two ribbon tails: a mark of quality given to a release (a custom format). */
export function RosetteIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="8" r="4.75" />
      <path d="M7.4 12L6.63 16.51Q6.5 17.3 7.2 16.92L9.3 15.78Q10 15.4 10.7 15.78L12.8 16.92Q13.5 17.3 13.37 16.51L12.6 12" />
    </Icon>
  )
}
