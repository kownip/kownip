import { Icon, type IconProps } from './Icon'

/** Cancel a running job: a stop square. */
export function StopIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="5" y="5" width="10" height="10" rx="1.8" />
    </Icon>
  )
}
