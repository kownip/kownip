import { Icon, type IconProps } from './Icon'

/** A card with another behind it: every item, all of them. */
export function CardsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="6" width="10.5" height="10.5" rx="1.5" />
      <path d="M6.5 3.5h8.5A1.5 1.5 0 0 1 16.5 5v8.5" />
    </Icon>
  )
}
