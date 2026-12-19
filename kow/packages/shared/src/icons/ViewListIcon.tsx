import { Icon, type IconProps } from './Icon'

/** Two items, each a picture with a long and a short line of text: the list view. The group of each item is one moving part. */
export function ViewListIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <g>
        <rect x="2.75" y="3.25" width="6.5" height="5" rx="1.25" />
        <path d="M12.75 4.25h4.5M12.75 7.25h2.5" />
      </g>
      <g>
        <rect x="2.75" y="11.75" width="6.5" height="5" rx="1.25" />
        <path d="M12.75 12.75h4.5M12.75 15.75h2.5" />
      </g>
    </Icon>
  )
}
