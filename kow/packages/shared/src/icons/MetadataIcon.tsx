import { Icon, type IconProps } from './Icon'

/** A page with a folded corner, code marks and lines of text: data about a title (metadata). */
export function MetadataIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5.5 2.5L11 2.5Q12 2.5 12.71 3.21L15.29 5.79Q16 6.5 16 7.5L16 16Q16 17.5 14.5 17.5L5.5 17.5Q4 17.5 4 16L4 4Q4 2.5 5.5 2.5z" />
      <path d="M12 2.5L12 5.3Q12 6.5 13.2 6.5L16 6.5" />
      <path d="M8.2 8.3 7 9.5l1.2 1.2M11.8 8.3 13 9.5l-1.2 1.2M10.6 8l-1.2 3" />
      <path d="M7 13.3h6M7 15.3h3.5" />
    </Icon>
  )
}
