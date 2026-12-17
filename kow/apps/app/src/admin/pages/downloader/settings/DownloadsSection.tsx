import { ChoiceList } from '@kow/shared'
import type { Downloader } from '../../../api/queries/downloader'
import { Field, FormGroup } from '../../../components/ModalForm'
import { SaveFooter } from './SectionFooter'
import { VERIFY_CHOICES, seedingOf, seedingPart, seedingProblems, type SeedingForm, type Verify } from './settingsModel'
import { useSettingsForm } from './useSettingsForm'

/** How a downloader in download mode treats a grab: a Usenet one checks its articles first, a torrent one seeds it. */
export function DownloadsSection({ client }: { client: Downloader }) {
  return client.kind === 'usenet' ? <VerifyForm client={client} /> : <SeedingForm client={client} />
}

function VerifyForm({ client }: { client: Downloader }) {
  const f = useSettingsForm({
    client,
    saved: { verify: client.verify ?? 'header' },
    problems: () => ({}),
    part: (form) => form,
  })
  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="Downloads settings">
        <FormGroup title="Article check" lead="How much of a release kownip checks on your provider before it downloads it.">
          <div className="mform-wide">
            <ChoiceList label="Article check" stacked value={f.form.verify} choices={VERIFY_CHOICES} onChange={(verify) => f.set({ verify: verify as Verify })} />
          </div>
        </FormGroup>
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
      {f.dialog}
    </>
  )
}

function SeedingForm({ client }: { client: Downloader }) {
  const f = useSettingsForm<SeedingForm>({
    client,
    saved: seedingOf(client),
    problems: seedingProblems,
    part: seedingPart,
    fields: { seed_ratio: 'seedRatio', seed_minutes: 'seedMinutes' },
  })
  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="Downloads settings">
        <FormGroup title="Seeding" lead="When kownip stops sharing a finished download with other peers.">
          <Field label="Stop seeding at ratio" hint="Leave it empty to seed with no end." error={f.errorOf('seedRatio')}>
            <input type="number" min={0} max={1000} step="0.1" value={f.form.seedRatio} placeholder="Never" onChange={(e) => f.set({ seedRatio: e.target.value })} />
          </Field>
          <Field label="Stop seeding after minutes" hint="Leave it empty to seed with no end." error={f.errorOf('seedMinutes')}>
            <input type="number" min={0} value={f.form.seedMinutes} placeholder="Never" onChange={(e) => f.set({ seedMinutes: e.target.value })} />
          </Field>
        </FormGroup>
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
      {f.dialog}
    </>
  )
}
