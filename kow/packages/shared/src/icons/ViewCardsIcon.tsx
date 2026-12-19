import { Icon, type IconProps } from './Icon'

/** Four tiles: the cards view. */
export function ViewCardsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="2.75" y="11.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="11.75" width="5.5" height="5.5" rx="1.5" />
    </Icon>
  )
}
