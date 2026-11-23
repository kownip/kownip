import { Icon, type IconProps } from './Icon'

/** Three stacked layers: qualities ranked one over another (a quality profile). */
export function LayersIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 3 17 6.5 10 10 3 6.5z" />
      <path d="M3 10l7 3.5 7-3.5" />
      <path d="M3 13.5l7 3.5 7-3.5" />
    </Icon>
  )
}
