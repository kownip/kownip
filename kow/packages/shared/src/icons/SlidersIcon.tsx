import { Icon, type IconProps } from './Icon'

/** Three sliders: a line each with a round knob on it. Each knob is its own group (`knob-1` to `knob-3`, top down),
    so a toggle can slide them one by one. The knobs are filled discs; the rest of the set is stroke only. */
export function SlidersIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 4h15M2.5 10h15M2.5 16h15" />
      <g className="knob knob-1"><circle cx="7" cy="4" r="1.7" fill="currentColor" /></g>
      <g className="knob knob-2"><circle cx="13" cy="10" r="1.7" fill="currentColor" /></g>
      <g className="knob knob-3"><circle cx="8" cy="16" r="1.7" fill="currentColor" /></g>
    </Icon>
  )
}
