import { useState } from 'react'
import { Segmented, Swatches, SCHEMES, applyScheme, readScheme, saveScheme, usePhoneLayout, type SchemeId } from '@kow/shared'

type Scheme = (typeof SCHEMES)[number]
const byId = (id: string) => SCHEMES.find((s) => s.id === id)
const byLabel = (label: string) => SCHEMES.find((s) => s.label === label)

/** The colour scheme: the accent and the glow behind the glass. Saved per user once moss can store it.
    Dragging across the options previews each one live; letting go keeps the one under the pointer. A wide screen shows
    a Segmented; a phone, where five names do not fit in one capsule, shows a dot in each scheme's colours (Swatches). */
export function ColorScheme() {
  const phone = usePhoneLayout()
  const [scheme, setScheme] = useState<SchemeId>(readScheme)
  const choose = (next: Scheme | undefined) => {
    if (!next) return
    setScheme(next.id)
    saveScheme(next.id)
  }
  // Over an option: show it. The gesture ended: back to what is saved (a release saves first).
  const preview = (hover: Scheme | undefined) => applyScheme(hover ? hover.id : readScheme())
  if (phone) {
    return (
      <Swatches
        label="Color scheme"
        options={SCHEMES}
        value={scheme}
        onPreview={(id) => preview(id ? byId(id) : undefined)}
        onChange={(id) => choose(byId(id))}
      />
    )
  }
  return (
    <Segmented
      label="Color scheme"
      options={SCHEMES.map((s) => s.label)}
      value={byId(scheme)!.label}
      onPreview={(label) => preview(label ? byLabel(label) : undefined)}
      onChange={(label) => choose(byLabel(label))}
    />
  )
}
