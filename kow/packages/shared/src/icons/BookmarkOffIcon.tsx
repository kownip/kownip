import { Icon, type IconProps } from './Icon'

/** Not monitored: the bookmark ribbon (BookmarkIcon) with a slash across it. */
export function BookmarkOffIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M6 2.5h8a1 1 0 0 1 1 1v13.5l-5-3.6-5 3.6V3.5a1 1 0 0 1 1-1z" />
      <path d="M3 3l14 14" />
    </Icon>
  )
}
