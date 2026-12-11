import { Icon, type IconProps } from './Icon'

/** Audio track: five sound-wave bars of different heights. */
export function AudioIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 8v4M7 5v10M10.5 3v14M14 6.5v7M17.5 8.5v3" />
    </Icon>
  )
}
