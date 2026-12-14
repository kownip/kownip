import './PresetGroup.css'

/** A short row of presets (the ranges of Insights): buttons in one hairline capsule, the chosen one pressed
    (`aria-pressed`). Each button chooses at once. It wraps on a narrow screen. Use `Segmented` for two to four options
    of a setting, and `Select` for a long list. */
export function PresetGroup<T extends string>({ label, options, labels, value, onChange }: {
  label: string
  options: readonly T[]
  labels: Record<T, string>
  value: T
  onChange: (value: T) => void
}) {
  return (
    <div className="preset-group" role="group" aria-label={label}>
      {options.map((option) => (
        <button key={option} type="button" aria-pressed={option === value} onClick={() => onChange(option)}>
          {labels[option]}
        </button>
      ))}
    </div>
  )
}
