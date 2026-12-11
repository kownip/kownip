import { Icon, type IconProps } from './Icon'

/** Power: a ring open at the top with a bar through the gap. Ends something for everyone (End room). */
export function PowerIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M10 3.5V10" />
      <path d="M6.2 6a6 6 0 1 0 7.6 0" />
    </Icon>
  )
}
