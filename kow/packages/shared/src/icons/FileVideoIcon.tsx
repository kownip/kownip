import { Icon, type IconProps } from './Icon'

/** Video files: a page with a folded corner and a play mark on it. */
export function FileVideoIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M11.5 2.5H6A1.5 1.5 0 0 0 4.5 4v12A1.5 1.5 0 0 0 6 17.5h8a1.5 1.5 0 0 0 1.5-1.5V6.5z" />
      <path d="M11.5 2.5v4h4" />
      <path d="M8.75 9.75v4l3.25-2z" />
    </Icon>
  )
}
