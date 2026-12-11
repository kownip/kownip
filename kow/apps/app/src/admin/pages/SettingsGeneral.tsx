import { useId } from 'react'
import { Segmented, SettingsGroup, SettingsRow } from '@kow/shared'
import { usePrefs, type RefreshSeconds } from '../prefs'

const REFRESH: { label: string; value: RefreshSeconds }[] = [
  { label: '5 s', value: 5 },
  { label: '15 s', value: 15 },
  { label: '60 s', value: 60 },
  { label: 'Off', value: 0 },
]

/** KOW's own preferences: they live in this browser, not in moss, and save as soon as they change. */
export function SettingsGeneral() {
  const [prefs, setPrefs] = usePrefs()
  const refreshId = useId()

  const refreshLabel = REFRESH.find((option) => option.value === prefs.refreshSeconds)?.label ?? '5 s'

  return (
    <>
      <SettingsGroup title="Refresh">
        <SettingsRow
          name="Refresh interval"
          nameId={refreshId}
          desc="How often lists and the dashboard check kownip for changes. A running job's log still updates live."
        >
          <Segmented
            label="Refresh interval"
            options={REFRESH.map((option) => option.label)}
            value={refreshLabel}
            onChange={(label) => {
              const next = REFRESH.find((option) => option.label === label)
              if (next) setPrefs({ refreshSeconds: next.value })
            }}
          />
        </SettingsRow>
      </SettingsGroup>
    </>
  )
}
