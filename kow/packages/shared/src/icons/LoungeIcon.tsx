import { Icon, type IconProps } from './Icon'

/** Lounge: a sofa seen from the front. */
export function LoungeIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M5 8.5V7a2 2 0 0 1 2-2h6a2 2 0 0 1 2 2v1.5" />
      <path d="M3.5 10.5a1.5 1.5 0 0 1 3 0V12h7v-1.5a1.5 1.5 0 0 1 3 0V14a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z" />
      <path d="M5.5 15v1.5M14.5 15v1.5" />
    </Icon>
  )
}
