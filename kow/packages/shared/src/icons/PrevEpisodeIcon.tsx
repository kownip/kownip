import { Icon, type IconProps } from './Icon'

/** Jump to the previous episode. Drawn in the 20px frame, stroke 1.5. */
export function PrevEpisodeIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5 5v10" />
      <path d="M14.8 4.8v10.4L7.3 10z" />
    </Icon>
  )
}
