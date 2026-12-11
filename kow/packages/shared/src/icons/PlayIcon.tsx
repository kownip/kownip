import { Icon, type IconProps } from './Icon'

/** The play glyph. Solid with `filled`, for a filled action, whose ink is the button's ground; a line glyph otherwise. */
export function PlayIcon({ filled, ...props }: IconProps & { filled?: boolean }) {
  return (
    <Icon {...(filled ? { fill: 'currentColor', stroke: 'none' } : {})} {...props}>
      <path d="M6.5 4.5v11l9-5.5z" />
    </Icon>
  )
}
