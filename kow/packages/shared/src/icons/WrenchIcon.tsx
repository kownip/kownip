import { Icon, type IconProps } from './Icon'

/** Edit settings: a wrench on the diagonal, its open jaw at the top right. */
export function WrenchIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M12.03 5.73a.75.75 0 0 0 0 1.05l1.2 1.2a.75.75 0 0 0 1.05 0l2.83-2.83a4.5 4.5 0 0 1-5.96 5.96l-5.18 5.18a1.59 1.59 0 0 1-2.25-2.25l5.18-5.18a4.5 4.5 0 0 1 5.96-5.96l-2.82 2.82z" />
    </Icon>
  )
}
