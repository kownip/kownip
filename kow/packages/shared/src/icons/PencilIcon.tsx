import { Icon, type IconProps } from './Icon'

/** Edit: a pencil on the diagonal, with its tip at the bottom left. */
export function PencilIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 16.5l.8-3.6L13.6 3.6a1.8 1.8 0 0 1 2.6 0l.2.2a1.8 1.8 0 0 1 0 2.6L7.1 15.7l-3.6.8z" />
      <path d="M12 5.2l2.8 2.8" />
    </Icon>
  )
}
