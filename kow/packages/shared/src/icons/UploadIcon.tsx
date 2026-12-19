import { Icon, type IconProps } from './Icon'

/** An arrow out of a tray: read a file in. */
export function UploadIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 13V4M6.5 7.5L10 4l3.5 3.5M4 16h12" />
    </Icon>
  )
}
