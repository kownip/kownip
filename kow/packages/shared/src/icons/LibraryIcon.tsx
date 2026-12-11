import { Icon, type IconProps } from './Icon'

/** Books on a shelf, with banded spines and one leaning. Browsing the libraries. */
export function LibraryIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="3" width="4" height="13" rx="1" />
      <path d="M2.5 6.5h4M2.5 12.5h4" />
      <rect x="7.5" y="5" width="3.5" height="11" rx="1" />
      <path d="M7.5 8h3.5" />
      <rect x="12.5" y="4" width="3.5" height="12" rx="1" transform="rotate(-14 14.25 16)" />
      <path d="M1.5 18h17" />
    </Icon>
  )
}
