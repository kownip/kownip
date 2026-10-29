import { Icon, type IconProps } from './Icon'

/** Select mode: one rounded square with a check, the front box of the select-all icon on its own, so the
 *  two read as a family and as different things (one box: choose rows; two boxes: choose them all). */
export function SelectModeIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3.5" y="3.5" width="13" height="13" rx="1.8" />
      <path d="m7 10.2 2.2 2.3 3.9-5" />
    </Icon>
  )
}
