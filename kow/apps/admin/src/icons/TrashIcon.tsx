import { Icon, type IconProps } from './Icon'

/** Remove: a bin with a lid and two ribs. */
export function TrashIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 6h12M8 6V3.8h4V6" />
      <path d="m6.4 6 .7 10.2h5.8L13.6 6" />
      <path d="M8.6 8.8v4.6M11.4 8.8v4.6" />
    </Icon>
  )
}
