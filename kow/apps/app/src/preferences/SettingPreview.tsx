import { EyeIcon } from '@kow/shared'

/** An eye button that demonstrates a setting without changing it. */
export function SettingPreview({ label, onClick }: { label: string; onClick: () => void }) {
  return <button type="button" className="icon-btn pf-tip-preview" aria-label={label} onClick={onClick}><EyeIcon /></button>
}
