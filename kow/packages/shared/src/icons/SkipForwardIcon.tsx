import { Icon, type IconProps } from './Icon'

type SkipSeconds = 5 | 10 | 15 | 30

const DIGITS: Record<SkipSeconds, readonly string[]> = {
  5: ['M14 20h2a1 1 0 0 0 1 -1v-1a1 1 0 0 0 -1 -1h-2v-3h3'],
  10: ['M12 14v6', 'M15 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0'],
  15: ['M12 14v6', 'M15 20h2a1 1 0 0 0 1 -1v-1a1 1 0 0 0 -1 -1h-2v-3h3'],
  30: ['M12 14h1.5a1.5 1.5 0 0 1 0 3h-.5h.5a1.5 1.5 0 0 1 0 3h-1.5', 'M17 15.5v3a1.5 1.5 0 0 0 3 0v-3a1.5 1.5 0 0 0 -3 0'],
}

/** Jump forward 5, 10, 15, or 30 seconds (default 10). Drawn from Tabler Icons (MIT licence, see THIRD-PARTY.md): rewind-forward-{5,10,15,30}. Drawn on a 24px grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function SkipForwardIcon({ seconds = 10, ...props }: { seconds?: number } & IconProps) {
  const digits = seconds === 5 || seconds === 10 || seconds === 15 || seconds === 30 ? DIGITS[seconds] : DIGITS[10]
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        <path d="M17 9l3 -3l-3 -3" />
        <path d="M8 17.918a5.997 5.997 0 0 1 -5 -5.918a6 6 0 0 1 6 -6h11" />
        {digits.map((d) => <path key={d} d={d} />)}
      </g>
    </Icon>
  )
}
