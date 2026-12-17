import { Icon, type IconProps } from './Icon'

/** Remove: a bin with a lid, a handle and two ribs. */
export function TrashIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 5.5h13" />
      <path d="M7.75 5.5V4.25a1 1 0 0 1 1-1h2.5a1 1 0 0 1 1 1V5.5" />
      <path d="M5 5.5l.7 9.6a1.5 1.5 0 0 0 1.5 1.4h5.6a1.5 1.5 0 0 0 1.5-1.4L15 5.5" />
      <path d="M8.5 8.75v4.5M11.5 8.75v4.5" />
    </Icon>
  )
}
