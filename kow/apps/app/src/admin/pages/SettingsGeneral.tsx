import { useId } from 'react'
import { ChoiceList, Segmented, SettingsGroup, SettingsRow } from '@kow/shared'
import { usePrefs, type ReduceTransparency, type RefreshSeconds } from '../prefs'

const THEMES = [
  { value: 'glass', label: 'Glass' },
  { value: 'flat-black', label: 'Flat black', hint: 'Coming soon', disabled: true },
  { value: 'original', label: 'Original', hint: 'Coming soon', disabled: true },
]

const TRANSPARENCY: { label: string; value: ReduceTransparency }[] = [
  { label: 'Follow system', value: 'system' },
  { label: 'On', value: 'on' },
  { label: 'Off', value: 'off' },
]

const REFRESH: { label: string; value: RefreshSeconds }[] = [
  { label: '5 s', value: 5 },
  { label: '15 s', value: 15 },
  { label: '60 s', value: 60 },
  { label: 'Off', value: 0 },
]

/** KOW's own preferences: they live in this browser, not in moss, and save as soon as they change. */
export function SettingsGeneral() {
  const [prefs, setPrefs] = usePrefs()
  const themeId = useId()
  const transparencyId = useId()
  const refreshId = useId()

  const transparencyLabel = TRANSPARENCY.find((option) => option.value === prefs.reduceTransparency)?.label ?? 'Follow system'
  const refreshLabel = REFRESH.find((option) => option.value === prefs.refreshSeconds)?.label ?? '5 s'

  return (
    <>
      <SettingsGroup title="Appearance">
        <SettingsRow name="Theme" nameId={themeId} desc="The look of kownip in this browser.">
          <ChoiceList
            label="Theme"
            choices={THEMES}
            value={prefs.theme}
            onChange={(value) => { if (value === 'glass') setPrefs({ theme: value }) }}
          />
        </SettingsRow>
        <SettingsRow
          name="Reduce transparency"
          nameId={transparencyId}
          desc="Swap glass for solid surfaces. Follow system uses your device setting."
        >
          <Segmented
            label="Reduce transparency"
            options={TRANSPARENCY.map((option) => option.label)}
            value={transparencyLabel}
            onChange={(label) => {
              const next = TRANSPARENCY.find((option) => option.label === label)
              if (next) setPrefs({ reduceTransparency: next.value })
            }}
          />
        </SettingsRow>
      </SettingsGroup>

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
