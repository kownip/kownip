import { Icon, type IconProps } from './Icon'

/** External: an arrow out of a box. A link that opens another website. */
export function ExternalIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M11.5 4h4.5v4.5" />
      <path d="M16 4l-7 7" />
      <path d="M14 11.5V15a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h3.5" />
    </Icon>
  )
}
