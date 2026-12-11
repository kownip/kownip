import { Icon, type IconProps } from './Icon'

/** An arrow into a tray: download the file. */
export function DownloadIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 3.5v9M6.5 9.5l3.5 3.5 3.5-3.5M4 16h12" />
    </Icon>
  )
}
