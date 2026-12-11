import { Icon, type IconProps } from './Icon'

/** A folder: a directory in a folder picker. */
export function FolderIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 5.5a1.5 1.5 0 0 1 1.5-1.5h3.4l1.6 1.8H16a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 16 16H4a1.5 1.5 0 0 1-1.5-1.5z" />
    </Icon>
  )
}
