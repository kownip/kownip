import { Icon, type IconProps } from './Icon'

/** A down arrow over a row of segments: the Download overview strip (one segment per episode). */
export function DownloadOverviewIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 3v7M7 7.5l3 3 3-3M3 15.5h2.5M8.75 15.5h2.5M14.5 15.5h2.5" />
    </Icon>
  )
}
