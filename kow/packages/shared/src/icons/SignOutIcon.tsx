import { Icon, type IconProps } from './Icon'

export function SignOutIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 3.5H6a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h2" />
      <path d="M12 6.5 15.5 10 12 13.5M15.5 10H8" />
    </Icon>
  )
}
