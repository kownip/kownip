import { PauseIcon, PlayIcon, useErrorToast } from '@kow/shared'
import { useResume, useSetPause, type DownloaderSettings, type UsenetSnapshot } from '../../../api/queries/downloader'
import { Field, FactList, FactRow, FormGroup, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { MIN_LIMIT_MB, pausedText } from '../downloaderModel'
import { SaveFooter } from './SectionFooter'
import { generalOf, generalPart, generalProblems } from './settingsModel'
import { useSettingsForm } from './useSettingsForm'

/** How fast kownip downloads, and whether it downloads now. The pause acts at once; the limit saves with the button. */
export function GeneralSection({ settings, usenet }: { settings: DownloaderSettings; usenet: UsenetSnapshot | null | undefined }) {
  const f = useSettingsForm({
    saved: generalOf(settings),
    problems: generalProblems,
    part: generalPart,
    fields: { speed_limit_bytes_per_second: 'mb' },
  })
  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="General settings">
        <FormGroup title="Speed" lead="Limit how fast kownip downloads. Playback and health checks are never limited.">
          <ToggleList>
            <ToggleRow label="Limit the download speed" checked={f.form.limited} onChange={(limited) => f.set({ limited })} />
          </ToggleList>
          <Field label="Speed limit" hint={`In MB/s. Use ${MIN_LIMIT_MB} or more.`} error={f.errorOf('mb')}>
            <input type="number" inputMode="decimal" min={MIN_LIMIT_MB} step={0.1} value={f.form.limited ? f.form.mb : ''} disabled={!f.form.limited}
              placeholder="No limit" onChange={(e) => f.set({ mb: e.target.value })} />
          </Field>
        </FormGroup>
        {usenet && <PauseGroup usenet={usenet} />}
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
    </>
  )
}

/** The pause of the downloads: its state, and the button that changes it at once. */
function PauseGroup({ usenet }: { usenet: UsenetSnapshot }) {
  const showError = useErrorToast()
  const pause = useSetPause()
  const resume = useResume()
  const busy = pause.isPending || resume.isPending
  return (
    <FormGroup title="Pause" lead="A pause holds downloads and their repair. Playback and health checks go on.">
      <FactList label="Pause">
        <FactRow term="Downloads">
          <span className="dlr-set-state">
            <span data-tone={usenet.paused ? 'warning' : undefined}>{usenet.paused ? pausedText(usenet) : 'Running'}</span>
            {usenet.paused ? (
              <button type="button" className="btn primary" disabled={busy} onClick={() => resume.mutate(undefined, { onError: (e) => showError(e, "Couldn't resume the downloads") })}>
                <PlayIcon />Resume
              </button>
            ) : (
              <button type="button" className="btn" disabled={busy} onClick={() => pause.mutate(null, { onError: (e) => showError(e, "Couldn't pause the downloads") })}>
                <PauseIcon />Pause
              </button>
            )}
          </span>
        </FactRow>
      </FactList>
    </FormGroup>
  )
}
