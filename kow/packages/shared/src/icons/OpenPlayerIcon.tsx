import { Icon, type IconProps } from './Icon'

/** Open the player page from the small window. Drawn from Lucide (ISC licence, see THIRD-PARTY.md): maximize-2. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function OpenPlayerIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M15 3h6v6" />
        <path d="m21 3-7 7" />
        <path d="m3 21 7-7" />
        <path d="M9 21H3v-6" />
      </g>
    </Icon>
  )
}
