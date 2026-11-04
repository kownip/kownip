import { useState } from 'react'
import { Segmented } from '@kow/shared'
import { CARD_SIZES, readSize, saveSize, type CardSize } from '../cardSize'

const LABELS: Record<CardSize, string> = { compact: 'Compact', medium: 'Medium', large: 'Large', 'x-large': 'X-Large' }

/** The one Appearance setting that works today: the poster size on Home. */
export function PosterSize() {
  const [size, setSize] = useState<CardSize>(readSize)
  return (
    <Segmented
      label="Poster size"
      options={CARD_SIZES.map((s) => LABELS[s])}
      value={LABELS[size]}
      onChange={(v) => { const next = CARD_SIZES.find((s) => LABELS[s] === v)!; setSize(next); saveSize(next) }}
    />
  )
}
