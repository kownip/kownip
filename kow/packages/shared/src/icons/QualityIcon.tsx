import { Icon, type IconProps } from './Icon'

/** Video quality: three sliders, each with its knob at a different place. */
export function QualityIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 5h5M12 5h5M3 10h1M8 10h9M3 15h8M15 15h2" />
      <circle cx="10" cy="5" r="1.75" />
      <circle cx="6" cy="10" r="1.75" />
      <circle cx="13" cy="15" r="1.75" />
    </Icon>
  )
}
