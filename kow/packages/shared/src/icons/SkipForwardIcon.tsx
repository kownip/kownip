import { Icon, type IconProps } from './Icon'

/** Jump forward ten seconds. Drawn from Tabler Icons (MIT licence, see THIRD-PARTY.md): rewind-forward-10. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function SkipForwardIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M17 9l3 -3l-3 -3" />
        <path d="M8 17.918a5.997 5.997 0 0 1 -5 -5.918a6 6 0 0 1 6 -6h11" />
        <path d="M12 14v6" />
        <path d="M15 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0" />
      </g>
    </Icon>
  )
}
