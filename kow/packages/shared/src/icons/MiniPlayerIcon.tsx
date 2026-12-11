import { Icon, type IconProps } from './Icon'

/** Shrink the player into a small window that stays while you browse. Drawn from Lucide (ISC licence, see THIRD-PARTY.md): picture-in-picture-2. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function MiniPlayerIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4" />
        <rect width="10" height="7" x="12" y="13" rx="2" />
      </g>
    </Icon>
  )
}
