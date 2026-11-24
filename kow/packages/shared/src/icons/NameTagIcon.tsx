import { Icon, type IconProps } from './Icon'

/** A gift tag with an angled body and a punched hole. */
export function NameTagIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M11 3h4.8A1.2 1.2 0 0 1 17 4.2V9l-7.6 7.6a1.4 1.4 0 0 1-2 0l-4-4a1.4 1.4 0 0 1 0-2L11 3Z" />
      <circle cx="13.7" cy="6.3" r="0.8" />
    </Icon>
  )
}
