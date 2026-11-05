import { Icon, type IconProps } from './Icon'

/** The corner card's size button. It shows the size the card is at: an outline of the card with a block in its
 *  bottom-right corner, small or medium. At the largest size it is the way back: two arrows closing in along the top-left
 *  to bottom-right diagonal (Lucide, ISC licence, see THIRD-PARTY.md: minimize-2, turned to that diagonal). Drawn on a 24px
 *  grid and scaled into the 20px frame, with the stroke raised to 1.8 so it still reads as 1.5. */
export function ResizeIcon({ level, ...props }: IconProps & { level: 'small' | 'medium' | 'large' }) {
  return (
    <Icon {...props}>
      <g transform="scale(0.8333)" strokeWidth={1.8}>
        {level === 'large' ? (
          <>
            <path d="M3.5 3.5 10 10" />
            <path d="M10 4v6H4" />
            <path d="m20.5 20.5-6.5-6.5" />
            <path d="M14 20v-6h6" />
          </>
        ) : (
          <>
            <rect x="2.5" y="5" width="19" height="14" rx="2.5" />
            {level === 'small'
              ? <rect x="13.5" y="12" width="5.5" height="4" rx="1" fill="currentColor" />
              : <rect x="9" y="9" width="10" height="7" rx="1.5" fill="currentColor" />}
          </>
        )}
      </g>
    </Icon>
  )
}
