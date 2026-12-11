import { Icon, type IconProps } from './Icon'

/** Nine dots in a 3×3 grid: a set of actions. Dots as `MoreIcon` draws them. */
export function GridIcon(props: IconProps) {
  return (
    <Icon {...props}>
      {[4.5, 10, 15.5].flatMap((y) => [4.5, 10, 15.5].map((x) => <circle key={`${x}-${y}`} cx={x} cy={y} r="1.1" />))}
    </Icon>
  )
}
