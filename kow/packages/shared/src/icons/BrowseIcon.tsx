import { Icon, type IconProps } from './Icon'

export function BrowseIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path fill="currentColor" stroke="none" d="M4 3A1 1 0 0 1 5 2h10a1 1 0 0 1 1 1zM3 5A1.25 1.25 0 0 1 4.25 3.75h11.5A1.25 1.25 0 0 1 17 5z" />
      <path className="browse-icon-box" fillRule="evenodd" stroke="none" d="M4 6.5h12a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-6a2 2 0 0 1 2-2zm4.5 2.5v5l4-2.5z" />
      <rect x="2" y="6.5" width="16" height="10" rx="2" />
      <path className="browse-icon-play" fill="currentColor" stroke="none" d="M8.5 9v5l4-2.5z" />
    </Icon>
  )
}
