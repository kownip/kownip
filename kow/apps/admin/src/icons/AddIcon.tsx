import { Icon, type IconProps } from './Icon'

/** Add: a plain plus. The stroke set's one stroke weight, round caps. */
export function AddIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 4v12M4 10h12" />
    </Icon>
  )
}
