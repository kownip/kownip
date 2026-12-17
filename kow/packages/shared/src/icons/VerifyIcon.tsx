import { Icon, type IconProps } from './Icon'

/** A shield with a check: a download that is checked before it is used (its PAR2 and its archives). */
export function VerifyIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 2.75 4.25 5v4.25c0 3.4 2.4 6.2 5.75 7.5 3.35-1.3 5.75-4.1 5.75-7.5V5z" />
      <path d="m7.5 9.9 1.8 1.8 3.3-3.5" />
    </Icon>
  )
}
