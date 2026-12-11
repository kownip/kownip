import { Icon, type IconProps } from './Icon'

/** Three stacked layers: qualities ranked one over another (a quality profile). */
export function LayersIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M11.43 3.72L15.57 5.78Q17 6.5 15.57 7.22L11.43 9.28Q10 10 8.57 9.28L4.43 7.22Q3 6.5 4.43 5.78L8.57 3.72Q10 3 11.43 3.72z" />
      <path d="M3 10L8.57 12.78Q10 13.5 11.43 12.78L17 10" />
      <path d="M3 13.5L8.57 16.28Q10 17 11.43 16.28L17 13.5" />
    </Icon>
  )
}
