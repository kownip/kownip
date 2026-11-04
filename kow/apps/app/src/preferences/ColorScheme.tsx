import { useState } from 'react'
import { Segmented, SCHEMES, applyScheme, readScheme, saveScheme, type SchemeId } from '@kow/shared'

const byLabel = (label: string) => SCHEMES.find((s) => s.label === label)

/** The colour scheme: the accent and the glow behind the glass. Saved per user once moss can store it.
    Dragging across the options previews each one live; letting go keeps the one under the lens. */
export function ColorScheme() {
  const [scheme, setScheme] = useState<SchemeId>(readScheme)
  return (
    <Segmented
      label="Color scheme"
      options={SCHEMES.map((s) => s.label)}
      value={SCHEMES.find((s) => s.id === scheme)!.label}
      onPreview={(label) => {
        // The lens is over an option: show it. The gesture ended: back to what is saved (a release saves first).
        const hover = label ? byLabel(label) : undefined
        applyScheme(hover ? hover.id : readScheme())
      }}
      onChange={(label) => {
        const next = byLabel(label)
        if (!next) return
        setScheme(next.id)
        saveScheme(next.id)
      }}
    />
  )
}
