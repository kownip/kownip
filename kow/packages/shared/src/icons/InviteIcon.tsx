import { Icon, type IconProps } from './Icon'

/** Invite: a person with a plus beside them. Drawn like `UsersIcon`. */
export function InviteIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="7" r="3" />
      <path d="M2.5 16.5c.7-3 2.8-4.5 5.5-4.5s4.8 1.5 5.5 4.5" />
      <path d="M15.5 5.5v5M13 8h5" />
    </Icon>
  )
}
