import { Icon, type IconProps } from './Icon'

/** Watch Party: a group of three, the middle one in front. The other two stop at the middle one's shoulders. */
export function WatchPartyIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="7.35" r="2.6" />
      <path d="M5.25 15.2v-.5a4.75 4.75 0 0 1 9.5 0v.5" />
      <circle cx="3.5" cy="8.6" r="1.7" />
      <path d="M.9 13.5v-.6a2.6 2.6 0 0 1 5.09-.75" />
      <circle cx="16.5" cy="8.6" r="1.7" />
      <path d="M19.1 13.5v-.6a2.6 2.6 0 0 0-5.09-.75" />
    </Icon>
  )
}
