import { Segmented, Swatches, SCHEMES, SCHEME, applyScheme, readScheme, saveScheme, usePhoneLayout, useStored } from '@kow/shared'

type Scheme = (typeof SCHEMES)[number]
const byId = (id: string) => SCHEMES.find((s) => s.id === id)
const byLabel = (label: string) => SCHEMES.find((s) => s.label === label)

/** The color palette: the accent, the selection wash and the glow behind the glass (the tokens are in tokens/schemes.css). It follows the user to other devices.
    Dragging across the options previews each one live; letting go keeps the one under the pointer. A wide screen shows
    a Segmented; a phone, where five names do not fit in one capsule, shows a dot in each palette's colours (Swatches). */
export function ColorPalette() {
  const phone = usePhoneLayout()
  const [scheme] = useStored(SCHEME)
  const choose = (next: Scheme | undefined) => {
    if (!next) return
    saveScheme(next.id)
  }
  // Over an option: show it. The gesture ended: back to what is saved (a release saves first).
  const preview = (hover: Scheme | undefined) => applyScheme(hover ? hover.id : readScheme())
  if (phone) {
    return (
      <Swatches
        label="Color palette"
        options={SCHEMES}
        value={scheme}
        onPreview={(id) => preview(id ? byId(id) : undefined)}
        onChange={(id) => choose(byId(id))}
      />
    )
  }
  return (
    <Segmented
      label="Color palette"
      options={SCHEMES.map((s) => s.label)}
      value={byId(scheme)!.label}
      onPreview={(label) => preview(label ? byLabel(label) : undefined)}
      onChange={(label) => choose(byLabel(label))}
    />
  )
}
