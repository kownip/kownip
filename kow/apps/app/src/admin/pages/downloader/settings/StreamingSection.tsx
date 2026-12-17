import { useState } from 'react'
import { ChoiceList, Slider } from '@kow/shared'
import { useFastStart } from '../../../api/queries/downloadClients'
import type { Downloader } from '../../../api/queries/downloader'
import { Field, FormGroup, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { accountRoles } from '../downloaderModel'
import { SaveFooter } from './SectionFooter'
import { GB, MIB, RANGES, UNHEALTHY_CHOICES, VERIFY_CHOICES, streamingOf, streamingPart, streamingProblems, type OnUnhealthy, type Verify } from './settingsModel'
import { useSettingsForm } from './useSettingsForm'

/** The store size slider ends here when the free space is not known. */
const UNKNOWN_CEILING = 100 * GB
/** Below this head size, a player can reach Usenet when it opens a file. */
const SAFE_HEAD_MIB = 16

/** How an on-demand downloader streams: the check before a release is added, fast start, read-ahead, what happens to a
    file that goes bad, and the connections each account keeps open. */
export function StreamingSection({ client }: { client: Downloader }) {
  const f = useSettingsForm({ client, saved: streamingOf(client), problems: streamingProblems(client), part: streamingPart(client) })
  const stats = useFastStart(client.id)
  const [advanced, setAdvanced] = useState(false)
  const { form } = f
  const off = !form.fast_start
  const ceiling = stats.data?.ceiling_bytes ?? UNKNOWN_CEILING
  const topGb = Math.max(1, Math.floor(Math.max(ceiling, form.fast_start_bytes) / GB))
  const [, ageMax] = RANGES.fast_start_max_age_days
  const number = (field: keyof typeof RANGES) => ({
    type: 'number' as const, value: form[field], min: RANGES[field][0], max: RANGES[field][1], disabled: off,
    onChange: (e: { target: { value: string } }) => f.set({ [field]: e.target.value }),
  })
  const accounts = accountRoles(client.accounts ?? [])

  return (
    <>
      <form id={f.formId} className="mform" onSubmit={f.submit} noValidate aria-label="Streaming settings">
        <FormGroup title="Article check" lead="How much of a release kownip checks on your provider before it adds the files to the library.">
          <div className="mform-wide">
            <ChoiceList label="Article check" stacked value={form.verify} choices={VERIFY_CHOICES} onChange={(verify) => f.set({ verify: verify as Verify })} />
          </div>
        </FormGroup>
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
        <FormGroup title="Read-ahead" lead="Fetch what someone is likely to play next, before they press play.">
          <ToggleList>
            <ToggleRow label="Continue Watching" disabled={off} checked={form.prefetch_continue} onChange={(prefetch_continue) => f.set({ prefetch_continue })} />
            <ToggleRow label="The next episode" disabled={off} checked={form.prefetch_next_episode} onChange={(prefetch_next_episode) => f.set({ prefetch_next_episode })} />
            <ToggleRow label="When the pointer rests on a title" disabled={off} checked={form.prefetch_hover} onChange={(prefetch_hover) => f.set({ prefetch_hover })} />
            <ToggleRow label="When a title page opens" disabled={off} checked={form.prefetch_title_open} onChange={(prefetch_title_open) => f.set({ prefetch_title_open })} />
          </ToggleList>
          <Field label="Connections for read-ahead" hint="On each account. An account with few connections gets fewer." error={f.errorOf('prefetch_connections')}>
            <input {...number('prefetch_connections')} />
          </Field>
        </FormGroup>
        <FormGroup title="Repair" lead="A file can lose articles after it is added. The health check finds it, and kownip tries to fix the file first.">
          <ToggleList>
            <ToggleRow label="Repair with PAR2" hint="kownip repairs the file from the release's PAR2 files, one file at a time."
              checked={form.repair} onChange={(repair) => f.set({ repair })} />
          </ToggleList>
        </FormGroup>
        <FormGroup title="When a file goes bad" lead="What kownip does when a file misses articles at two health checks in a row, and repair is off or fails.">
          <div className="mform-wide">
            <ChoiceList label="When a file goes bad" stacked value={form.on_unhealthy} choices={UNHEALTHY_CHOICES}
              onChange={(on_unhealthy) => f.set({ on_unhealthy: on_unhealthy as OnUnhealthy })} />
          </div>
        </FormGroup>
        <FormGroup title="Connections kept open" lead="Kept open on each account while nothing plays, so a stream starts at once. Empty keeps 2, or fewer to fit.">
          {accounts.map(({ account, role }) => (
            <Field key={account.id} label={account.name} hint={`${role} · ${account.connections} connections`}>
              <input type="number" min={0} max={account.connections} value={form.idle[account.id] ?? ''} placeholder={String(Math.min(2, account.connections))}
                onChange={(e) => f.set({ idle: { ...form.idle, [account.id]: e.target.value } })} />
            </Field>
          ))}
          {f.errorOf('idle') && <span className="mform-error mform-wide" role="alert">{f.errorOf('idle')}</span>}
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
          <Field label="Pointer rest time" hint="In milliseconds, before read-ahead starts." error={f.errorOf('prefetch_hover_dwell_ms')}>
            <input {...number('prefetch_hover_dwell_ms')} />
          </Field>
          <Field label="Requests per minute" hint="Read-ahead requests each user may make." error={f.errorOf('prefetch_per_minute')}>
            <input {...number('prefetch_per_minute')} />
          </Field>
        </FormGroup>
      </form>
      <SaveFooter formId={f.formId} dirty={f.dirty} saving={f.saving} refusal={f.refusal} onCancel={f.cancel} />
      {f.dialog}
    </>
  )
}
