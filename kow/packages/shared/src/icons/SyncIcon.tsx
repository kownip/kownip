import { Icon, type IconProps } from './Icon'

/** Sync: two curved arrows chasing each other around a circle. */
export function SyncIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.4 7.8A6 6 0 0 1 14.8 6.4" />
      <path d="M14.8 3.6v2.8H12" />
      <path d="M15.6 12.2A6 6 0 0 1 5.2 13.6" />
      <path d="M5.2 16.4v-2.8H8" />
    </Icon>
  )
}
