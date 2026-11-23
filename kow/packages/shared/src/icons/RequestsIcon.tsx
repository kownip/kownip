import { Icon, type IconProps } from './Icon'

/** An inbox tray: titles people asked for, waiting to be handled. */
export function RequestsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.44 9.96L4.56 6.04Q5 4.5 6.6 4.5L13.4 4.5Q15 4.5 15.44 6.04L16.56 9.96Q17 11.5 17 13.1L17 15.4Q17 17 15.4 17L4.6 17Q3 17 3 15.4L3 13.1Q3 11.5 3.44 9.96z" />
      <path d="M3 11.5L6.2 11.5Q7 11.5 7.36 12.22L7.64 12.78Q8 13.5 8.8 13.5L11.2 13.5Q12 13.5 12.36 12.78L12.64 12.22Q13 11.5 13.8 11.5L17 11.5" />
    </Icon>
  )
}
