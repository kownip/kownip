import { Icon, type IconProps } from './Icon'

/** Select all: a rounded square with a check, and behind it a second square of the same size and the
 *  same corner radius, stepped up and to the right. Only the part of the back square the front one
 *  does not cover is drawn: its top edge and right edge, plus its top-left and bottom-right
 *  corners, which run into the front square's outline so the two read as equal boxes.
 *  The sheets never overlap, so there is nothing to mask. The stroke is the set's own 1.5 with round
 *  caps and joins, so it sits with the other toolbar icons. */
export function SelectAllIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.4 6.6V6A1.8 1.8 0 0 1 6.2 4.2H14.6A1.8 1.8 0 0 1 16.4 6V13.8A1.8 1.8 0 0 1 14.6 15.6H14" />
      <rect x="2" y="6.6" width="12" height="11.4" rx="1.8" />
      <path d="m5.2 12.4 2.3 2.4 4-5.2" />
    </Icon>
  )
}
