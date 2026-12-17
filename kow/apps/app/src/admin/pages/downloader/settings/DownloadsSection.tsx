import { ChoiceList } from '@kow/shared'
import type { DownloaderSettings } from '../../../api/queries/downloader'
import { FormGroup, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { SaveFooter } from './SectionFooter'
import { UNHEALTHY_CHOICES, VERIFY_CHOICES, downloadsOf } from './settingsModel'
import { useSettingsForm } from './useSettingsForm'

/** How a release is checked before it is imported, and what happens to a file that goes bad. */
export function DownloadsSection({ settings }: { settings: DownloaderSettings }) {
  const f = useSettingsForm({
    saved: downloadsOf(settings),
    problems: () => ({}),
    part: (form) => form,
  })
  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="Downloads settings">
        <FormGroup title="Article check" lead="How much of a release kownip checks on the servers before it imports it.">
          <div className="mform-wide">
            <ChoiceList label="Article check" stacked value={f.form.verify} choices={VERIFY_CHOICES}
              onChange={(verify) => f.set({ verify: verify as typeof f.form.verify })} />
          </div>
        </FormGroup>
        <FormGroup title="Repair" lead="A file can lose articles after it is imported. The health check finds it, and kownip tries to fix the file first.">
          <ToggleList>
            <ToggleRow label="Repair with PAR2" hint="kownip repairs the file from the release's PAR2 files, one file at a time."
              checked={f.form.repair === 'on'} onChange={(on) => f.set({ repair: on ? 'on' : 'off' })} />
          </ToggleList>
        </FormGroup>
        <FormGroup title="When a file stays broken" lead="What kownip does when a file misses articles at two health checks in a row, and repair is off or fails.">
          <div className="mform-wide">
            <ChoiceList label="When a file stays broken" stacked value={f.form.on_unhealthy} choices={UNHEALTHY_CHOICES}
              onChange={(on_unhealthy) => f.set({ on_unhealthy: on_unhealthy as typeof f.form.on_unhealthy })} />
          </div>
        </FormGroup>
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
    </>
  )
}
