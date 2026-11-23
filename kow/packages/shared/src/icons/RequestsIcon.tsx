import { Icon, type IconProps } from './Icon'

/** An inbox tray: titles people asked for, waiting to be handled. */
export function RequestsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 11.5 5 4.5h10l2 7v4A1.5 1.5 0 0 1 15.5 17h-11A1.5 1.5 0 0 1 3 15.5z" />
      <path d="M3 11.5h4l1 2h4l1-2h4" />
    </Icon>
  )
}
