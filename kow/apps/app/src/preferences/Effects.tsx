import { ChoiceList, Segmented, useLook, type SystemSwitch } from '@kow/shared'

const SURFACES = [
  { value: 'glass', label: 'Glass' },
  { value: 'flat-black', label: 'Flat black', hint: 'Coming soon', disabled: true },
  { value: 'original', label: 'Original', hint: 'Coming soon', disabled: true },
]

const SWITCH: { label: string; value: SystemSwitch }[] = [
  { label: 'Follow system', value: 'system' },
  { label: 'On', value: 'on' },
  { label: 'Off', value: 'off' },
]

/** How panels and menus look. Only Glass is built; the other two show as coming soon. */
export function SurfaceStyle() {
  const [look, setLook] = useLook()
  return (
    <ChoiceList
      label="Surface style"
      choices={SURFACES}
      value={look.theme}
      onChange={(value) => { if (value === 'glass') setLook({ theme: value }) }}
    />
  )
}

/** Follow system, On or Off. Saved in this browser and applied at once. */
function SystemSwitchControl({ label, setting }: { label: string; setting: 'reduceTransparency' | 'reduceMotion' }) {
  const [look, setLook] = useLook()
  return (
    <Segmented
      label={label}
      options={SWITCH.map((option) => option.label)}
      value={SWITCH.find((option) => option.value === look[setting])!.label}
      onChange={(next) => {
        const option = SWITCH.find((item) => item.label === next)
        if (option) setLook({ [setting]: option.value })
      }}
    />
  )
}

/** Swap glass for solid surfaces, or follow the device setting. */
export const ReduceTransparencyControl = () => <SystemSwitchControl label="Reduce transparency" setting="reduceTransparency" />

/** Swap slides and zooms for quick fades, or follow the device setting. */
export const ReduceMotionControl = () => <SystemSwitchControl label="Reduce motion" setting="reduceMotion" />
