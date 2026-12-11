import { Icon, type IconProps } from './Icon'

/** A disk drive with a light: the library mounted as a folder on the server. */
export function DriveIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.6 5h10.8a1.5 1.5 0 0 1 1.4 1l1.7 5v3.5a1.5 1.5 0 0 1-1.5 1.5H3a1.5 1.5 0 0 1-1.5-1.5V11l1.7-5a1.5 1.5 0 0 1 1.4-1z" />
      <path d="M1.5 11h17M14.5 13.5h.01" />
    </Icon>
  )
}
