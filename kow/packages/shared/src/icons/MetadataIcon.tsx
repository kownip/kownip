import { Icon, type IconProps } from './Icon'

/** A page with a folded corner, code marks and lines of text: data about a title (metadata). */
export function MetadataIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5.5 2.5H12l4 4v9.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 4 16V4a1.5 1.5 0 0 1 1.5-1.5z" />
      <path d="M12 2.5v4h4" />
      <path d="M8.2 8.3 7 9.5l1.2 1.2M11.8 8.3 13 9.5l-1.2 1.2M10.6 8l-1.2 3" />
      <path d="M7 13.3h6M7 15.3h3.5" />
    </Icon>
  )
}
