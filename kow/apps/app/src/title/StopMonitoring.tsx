// The "Stop monitoring" box of a file delete. A monitored film or episode with no file is missing, so search downloads
// it again: the box is on, and moss stops monitoring it in the delete itself.
import { Checkbox } from '@kow/shared'
import type { TitleRef } from '../queries/titleAdmin'

export function StopMonitoring({ kind, checked, onChange }: { kind: TitleRef['kind']; checked: boolean; onChange: (on: boolean) => void }) {
  const what = kind === 'series' ? 'Episodes' : 'A movie'
  return (
    <div className="tdf-checks">
      <Checkbox label="Stop monitoring" checked={checked} onChange={(e) => onChange(e.currentTarget.checked)} />
      <span className="tdf-hint">{checked
        ? `${what} with no file left ${kind === 'series' ? 'are' : 'is'} not downloaded again.`
        : `${what} with no file left can be downloaded again.`}</span>
    </div>
  )
}
