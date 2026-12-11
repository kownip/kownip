import { Icon, type IconProps } from './Icon'

/** Jump back ten seconds. Drawn from Tabler Icons (MIT licence, see THIRD-PARTY.md): rewind-backward-10. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function SkipBackIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M7 9l-3 -3l3 -3" />
        <path d="M15.997 17.918a6.002 6.002 0 0 0 -.997 -11.918h-11" />
        <path d="M6 14v6" />
        <path d="M9 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0" />
      </g>
    </Icon>
  )
}
