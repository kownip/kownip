import { useState } from 'react'
import { Slider } from '@kow/shared'
import { useFastStart } from '../../../api/queries/downloadClients'
import type { DownloaderSettings } from '../../../api/queries/downloader'
import { Field, FormGroup, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { SaveFooter } from './SectionFooter'
import { GB, MIB, RANGES, streamingOf, streamingPart, streamingProblems } from './settingsModel'
import { useSettingsForm } from './useSettingsForm'

/** The store size slider ends here when the free space is not known (no server yet). */
const UNKNOWN_CEILING = 100 * GB
/** Below this head size, a player can reach Usenet when it opens a file. */
const SAFE_HEAD_MIB = 16

/** Fast start and download ahead: what kownip keeps on disk and fetches early, so that playback starts at once. `server`
    is a Usenet server whose store tells how large the store may grow. */
export function StreamingSection({ settings, server }: { settings: DownloaderSettings; server: string | undefined }) {
  const f = useSettingsForm({ saved: streamingOf(settings), problems: streamingProblems, part: streamingPart })
  const stats = useFastStart(server)
  const [advanced, setAdvanced] = useState(false)
  const { form } = f
  const off = !form.fast_start
  const ceiling = stats.data?.ceiling_bytes ?? UNKNOWN_CEILING
  const topGb = Math.max(1, Math.floor(Math.max(ceiling, form.fast_start_bytes) / GB))
  const [, ageMax] = RANGES.fast_start_max_age_days
  const number = (field: 'fast_start_max_age_days' | 'prefetch_connections' | 'prefetch_hover_dwell_ms' | 'prefetch_per_minute') => ({
    type: 'number' as const, value: form[field], min: RANGES[field][0], max: RANGES[field][1], disabled: off,
    onChange: (e: { target: { value: string } }) => f.set({ [field]: e.target.value }),
  })

  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="Streaming settings">
        <FormGroup title="Fast start" lead="Keep the start and end of played files on this server, so playback starts without waiting for your provider.">
          <ToggleList>
            <ToggleRow label="Fast start" checked={form.fast_start} onChange={(fast_start) => f.set({ fast_start })} />
          </ToggleList>
          <div className="mform-wide dlr-set-slider">
            <Slider label="Store size" value={Math.round(form.fast_start_bytes / GB)} min={1} max={topGb} format={(gb) => `${gb} GB`} disabled={off}
              onChange={(gb) => f.set({ fast_start_bytes: gb * GB })} />
            {f.errorOf('fast_start_bytes') && <span className="mform-error" role="alert">{f.errorOf('fast_start_bytes')}</span>}
          </div>
          <Field label="Remove files not played for" hint={`In days, 0 to ${ageMax}. 0 keeps them until the store needs the space.`} error={f.errorOf('fast_start_max_age_days')}>
            <input {...number('fast_start_max_age_days')} />
          </Field>
        </FormGroup>
        <FormGroup title="Download ahead" lead="Fetch what someone is likely to play next, before they press play.">
          <ToggleList>
            <ToggleRow label="Continue Watching" disabled={off} checked={form.prefetch_continue} onChange={(prefetch_continue) => f.set({ prefetch_continue })} />
            <ToggleRow label="The next episode" disabled={off} checked={form.prefetch_next_episode} onChange={(prefetch_next_episode) => f.set({ prefetch_next_episode })} />
            <ToggleRow label="When the pointer rests on a title" disabled={off} checked={form.prefetch_hover} onChange={(prefetch_hover) => f.set({ prefetch_hover })} />
            <ToggleRow label="When a title page opens" disabled={off} checked={form.prefetch_title_open} onChange={(prefetch_title_open) => f.set({ prefetch_title_open })} />
          </ToggleList>
          <Field label="Connections for download ahead" hint="On each server. A server with few connections gets fewer." error={f.errorOf('prefetch_connections')}>
            <input {...number('prefetch_connections')} />
          </Field>
        </FormGroup>
        <FormGroup title="Advanced" fold={{ open: advanced, onToggle: () => setAdvanced((open) => !open) }}>
          <div className="mform-wide dlr-set-slider">
            <Slider label="Head size" value={Math.round(form.fast_start_head_bytes / MIB)} min={4} max={256} format={(mb) => `${mb} MB`} disabled={off}
              onChange={(mb) => f.set({ fast_start_head_bytes: mb * MIB })} />
            {form.fast_start_head_bytes < SAFE_HEAD_MIB * MIB && <span className="mform-hint">Below {SAFE_HEAD_MIB} MB, players may reach Usenet when opening a file.</span>}
            {f.errorOf('fast_start_head_bytes') && <span className="mform-error" role="alert">{f.errorOf('fast_start_head_bytes')}</span>}
          </div>
          <div className="mform-wide dlr-set-slider">
            <Slider label="Tail size" value={Math.round(form.fast_start_tail_bytes / MIB)} min={0} max={32} format={(mb) => `${mb} MB`} disabled={off}
              onChange={(mb) => f.set({ fast_start_tail_bytes: mb * MIB })} />
            {f.errorOf('fast_start_tail_bytes') && <span className="mform-error" role="alert">{f.errorOf('fast_start_tail_bytes')}</span>}
          </div>
          <Field label="Pointer rest time" hint="In milliseconds, before download ahead starts." error={f.errorOf('prefetch_hover_dwell_ms')}>
            <input {...number('prefetch_hover_dwell_ms')} />
          </Field>
          <Field label="Requests per minute" hint="Download ahead requests each user may make." error={f.errorOf('prefetch_per_minute')}>
            <input {...number('prefetch_per_minute')} />
          </Field>
        </FormGroup>
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
    </>
  )
}
