import { Icon, type IconProps } from './Icon'

/** Jump to the next episode. Drawn in the 20px frame, stroke 1.5. */
export function NextEpisodeIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5.2 4.8v10.4L12.7 10z" />
      <path d="M15 5v10" />
    </Icon>
  )
}
