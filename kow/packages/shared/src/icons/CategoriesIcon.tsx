import { Icon, type IconProps } from './Icon'

/** Four slightly rounded squares in a grid. Personal shortcuts, the saved groupings of titles. With `on`, the bottom right
    square fills in (it grows from its centre; style `.cat-fill[data-on]` to animate). */
export function CategoriesIcon({ on = false, ...props }: IconProps & { on?: boolean }) {
  return (
    <Icon {...props}>
      <rect x="2.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="2.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="2.75" y="11.75" width="5.5" height="5.5" rx="1.5" />
      <rect x="11.75" y="11.75" width="5.5" height="5.5" rx="1.5" />
      <rect className="cat-fill" data-on={on || undefined} x="11.75" y="11.75" width="5.5" height="5.5" rx="1.5" fill="currentColor" />
    </Icon>
  )
}
