import { Icon, type IconProps } from './Icon'

/** Four cards in a grid: the cards view. */
export function ViewCardsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="3" width="5.75" height="5.75" rx="1.5" />
      <rect x="11.25" y="3" width="5.75" height="5.75" rx="1.5" />
      <rect x="3" y="11.25" width="5.75" height="5.75" rx="1.5" />
      <rect x="11.25" y="11.25" width="5.75" height="5.75" rx="1.5" />
    </Icon>
  )
}
