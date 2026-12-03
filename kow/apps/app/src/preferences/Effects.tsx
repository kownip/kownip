import { ChoiceList, Segmented, useLook, type ReduceTransparency } from '@kow/shared'

const SURFACES = [
  { value: 'glass', label: 'Glass' },
  { value: 'flat-black', label: 'Flat black', hint: 'Coming soon', disabled: true },
  { value: 'original', label: 'Original', hint: 'Coming soon', disabled: true },
]

const TRANSPARENCY: { label: string; value: ReduceTransparency }[] = [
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

/** Swap glass for solid surfaces, or follow the device setting. Saved in this browser and applied at once. */
export function ReduceTransparencyControl() {
  const [look, setLook] = useLook()
  const label = TRANSPARENCY.find((option) => option.value === look.reduceTransparency)?.label ?? 'Follow system'
  return (
    <Segmented
      label="Reduce transparency"
      options={TRANSPARENCY.map((option) => option.label)}
      value={label}
      onChange={(next) => {
        const option = TRANSPARENCY.find((item) => item.label === next)
        if (option) setLook({ reduceTransparency: option.value })
      }}
    />
  )
}
