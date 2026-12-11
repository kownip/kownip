import { Icon, type IconProps } from './Icon'

/** Pause. Drawn from Lucide (ISC licence, see THIRD-PARTY.md): pause. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function PauseIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <rect x="14" y="3" width="5" height="18" rx="1" />
        <rect x="5" y="3" width="5" height="18" rx="1" />
      </g>
    </Icon>
  )
}
