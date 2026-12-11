import { Icon, type IconProps } from './Icon'

type SkipSeconds = 5 | 10 | 15 | 30

const DIGITS: Record<SkipSeconds, readonly string[]> = {
  5: ['M8 20h2a1 1 0 0 0 1 -1v-1a1 1 0 0 0 -1 -1h-2v-3h3'],
  10: ['M6 14v6', 'M9 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0'],
  15: ['M6 14v6', 'M9 20h2a1 1 0 0 0 1 -1v-1a1 1 0 0 0 -1 -1h-2v-3h3'],
  30: ['M6 14h1.5a1.5 1.5 0 0 1 0 3h-.5h.5a1.5 1.5 0 0 1 0 3h-1.5', 'M11 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0'],
}

/** Jump back 5, 10, 15, or 30 seconds (default 10). Drawn from Tabler Icons (MIT licence, see THIRD-PARTY.md): rewind-backward-{5,10,15,30}. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function SkipBackIcon({ seconds = 10, ...props }: { seconds?: number } & IconProps) {
  const digits = seconds === 5 || seconds === 10 || seconds === 15 || seconds === 30 ? DIGITS[seconds] : DIGITS[10]
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M7 9l-3 -3l3 -3" />
        <path d="M15.997 17.918a6.002 6.002 0 0 0 -.997 -11.918h-11" />
        {digits.map((d) => <path key={d} d={d} />)}
      </g>
    </Icon>
  )
}
