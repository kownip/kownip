import { Icon, type IconProps } from './Icon'

/** Sound off. Drawn from Lucide (ISC licence, see THIRD-PARTY.md): volume-x. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function MutedIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M11 4.702a.7.7 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.7.7 0 0 0 11 19.298z" />
        <path d="m16.5 14.5 5-5" />
        <path d="m16.5 9.5 5 5" />
      </g>
    </Icon>
  )
}
