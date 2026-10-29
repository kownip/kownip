import { Icon, type IconProps } from './Icon'

/** A 14px circle with an exclamation mark, for a page's error state. It keeps flat caps: the mark's
 *  dot is a near-zero-length line, and the set's round caps would swell it. */
export function ErrorIcon(props: IconProps) {
  return (
    <Icon viewBox="0 0 14 14" roundCaps={false} {...props}>
      <circle cx="7" cy="7" r="5.5" />
      <path d="M7 4v3.5M7 9.6v.2" />
    </Icon>
  )
}
