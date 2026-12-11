import { Icon, type IconProps } from './Icon'

/** Subtitles: a caption frame with two lines of text. */
export function SubtitlesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="4.5" width="15" height="11" rx="2.5" />
      <path d="M6 9.5h3M11 9.5h3M6 12.5h5M13 12.5h1" />
    </Icon>
  )
}
