import { Icon, type IconProps } from './Icon'

/** A key: a round bow and a shaft with two teeth. */
export function KeyIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="6.5" cy="13.5" r="3" />
      <path d="m8.7 11.3 7.3-7.3M13.5 6.5 16 9M11.5 8.5 13.5 10.5" />
    </Icon>
  )
}
