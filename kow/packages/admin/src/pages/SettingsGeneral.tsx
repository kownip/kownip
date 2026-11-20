import { useId } from 'react'
import { ChoiceList, Segmented, Surface, TextInput } from '@kow/shared'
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
  const urlId = useId()

  const transparencyLabel = TRANSPARENCY.find((option) => option.value === prefs.reduceTransparency)?.label ?? 'Follow system'
  const refreshLabel = REFRESH.find((option) => option.value === prefs.refreshSeconds)?.label ?? '5 s'

  return (
    <div className="set-groups">
      <h3 className="set-group">Appearance</h3>
      <Surface variant="panel" className="set-panel">
        <ul className="set-rows">
          <li className="set-row">
            <div className="set-text">
              <span className="set-name" id={themeId}>Theme</span>
              <span className="set-desc">The look of kownip in this browser.</span>
            </div>
            <div className="set-control">
              <ChoiceList
                label="Theme"
                choices={THEMES}
                value={prefs.theme}
                onChange={(value) => { if (value === 'glass') setPrefs({ theme: value }) }}
              />
            </div>
          </li>
          <li className="set-row">
            <div className="set-text">
              <span className="set-name" id={transparencyId}>Reduce transparency</span>
              <span className="set-desc">Swap glass for solid surfaces. Follow system uses your device setting.</span>
            </div>
            <div className="set-control">
              <Segmented
                label="Reduce transparency"
                options={TRANSPARENCY.map((option) => option.label)}
                value={transparencyLabel}
                onChange={(label) => {
                  const next = TRANSPARENCY.find((option) => option.label === label)
                  if (next) setPrefs({ reduceTransparency: next.value })
                }}
              />
            </div>
          </li>
        </ul>
      </Surface>

      <h3 className="set-group">Address</h3>
      <Surface variant="panel" className="set-panel">
        <ul className="set-rows">
          <li className="set-row">
            <div className="set-text">
              <span className="set-name" id={urlId}>External URL</span>
              <span className="set-desc">The address people use to reach this server from outside, such as https://kownip.example.com. Links kownip shows or copies will use it.</span>
              <span className="set-meta">Waiting on a server setting for it.</span>
            </div>
            <div className="set-control">
              <TextInput aria-labelledby={urlId} placeholder="https://kownip.example.com" spellCheck={false} autoComplete="off" value="" disabled onChange={() => undefined} />
            </div>
          </li>
        </ul>
      </Surface>

      <h3 className="set-group">Refresh</h3>
      <Surface variant="panel" className="set-panel">
        <ul className="set-rows">
          <li className="set-row">
            <div className="set-text">
              <span className="set-name" id={refreshId}>Refresh interval</span>
              <span className="set-desc">How often lists and the dashboard check kownip for changes. A running job's log still updates live.</span>
            </div>
            <div className="set-control">
              <Segmented
                label="Refresh interval"
                options={REFRESH.map((option) => option.label)}
                value={refreshLabel}
                onChange={(label) => {
                  const next = REFRESH.find((option) => option.label === label)
                  if (next) setPrefs({ refreshSeconds: next.value })
                }}
              />
            </div>
          </li>
        </ul>
      </Surface>
    </div>
  )
}
