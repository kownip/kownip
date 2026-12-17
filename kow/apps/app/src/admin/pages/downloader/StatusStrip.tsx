import { useState, type ReactNode } from 'react'
import { ChevronIcon, Menu, PauseIcon, PlayIcon, Select, Surface, WarningIcon, useErrorToast, type MenuEntry } from '@kow/shared'
import { useResume, useSetPause, useChangeSettings, type UsenetSnapshot } from '../../api/queries/downloader'
import { Sparkline } from '../../components/Sparkline'
import { bytes } from '../acquisition/queueModel'
import { LIMIT_CHOICES_MB, MAX_LIMIT_MB, MAX_PAUSE_MINUTES, MB, MIN_LIMIT_MB, PAUSE_CHOICES, isIdle, leftText, limitBytes, limitLabel, lowOnSpace, pausedText, rate } from './downloaderModel'
import { NumberDialog } from './NumberDialog'

type Asking = 'pause' | 'limit' | null

/** The line over the Usenet tabs: pause, the speed now and a little history of it, the limit, what is left and the free
    space. `end` is the room at the right, for the page's Settings button. */
export function StatusStrip({ usenet: u, end }: { usenet: UsenetSnapshot; end?: ReactNode }) {
  const showError = useErrorToast()
  const setPause = useSetPause()
  const resume = useResume()
  const setLimit = useChangeSettings()
  const [asking, setAsking] = useState<Asking>(null)
  const idle = isIdle(u)
  const left = leftText(u)
  const tight = lowOnSpace(u)
  const busy = setPause.isPending || resume.isPending

  const pauseFor = (minutes: number | null) => setPause.mutate(minutes, { onError: (err) => showError(err, "Couldn't pause the downloads") })
  const limitTo = (limit: number | null) => setLimit.mutate({ speed_limit_bytes_per_second: limit }, { onError: (err) => showError(err, "Couldn't change the speed limit") })

  const pauseItems: MenuEntry[] = [
    { group: 'Pause for' },
    ...PAUSE_CHOICES.map((choice) => ({ label: choice.label, onSelect: () => pauseFor(choice.minutes) })),
    { label: 'Custom…', onSelect: () => setAsking('pause') },
    'separator',
    { label: 'Until I resume', onSelect: () => pauseFor(null) },
  ]

  const current = u.speed_limit_bytes_per_second
  const preset = LIMIT_CHOICES_MB.find((mb) => mb * MB === current)
  const limitItems: MenuEntry[] = [
    { label: 'No limit', checked: current == null, onSelect: () => limitTo(null) },
    ...LIMIT_CHOICES_MB.map((mb) => ({ label: `${mb} MB/s`, checked: preset === mb, onSelect: () => limitTo(mb * MB) })),
    { label: 'Custom…', checked: current != null && preset === undefined, onSelect: () => setAsking('limit') },
  ]

  return (
    <Surface variant="panel" as="section" className="dlr-strip" aria-label="Downloader status" data-state={u.paused ? 'paused' : idle ? 'idle' : 'running'}>
      <div className="dlr-pause" role="group" aria-label="Pause">
        {u.paused ? (
          <button type="button" className="btn primary dlr-pause-main" disabled={busy} onClick={() => resume.mutate(undefined, { onError: (err) => showError(err, "Couldn't resume the downloads") })}>
            <PlayIcon />Resume
          </button>
        ) : (
          <button type="button" className="btn dlr-pause-main" disabled={busy} onClick={() => pauseFor(null)}>
            <PauseIcon />Pause
          </button>
        )}
        <Menu label="Pause for" triggerLabel="Pause for…" triggerClassName="btn dlr-pause-more" items={pauseItems} disabled={busy} alignStart>
          <ChevronIcon />
        </Menu>
      </div>

      <div className="dlr-stat dlr-speed">
        <span className="dlr-cap">Speed</span>
        {u.paused ? (
          <span className="dlr-val" data-tone="warning">{pausedText(u)}</span>
        ) : idle ? (
          <span className="dlr-val" data-tone="faint">Idle</span>
        ) : (
          <span className="dlr-val dlr-now">
            <span>{rate(u.rate_bytes_per_second)}</span>
            <Sparkline values={u.rate_history} label={`Download speed over the last 5 minutes, now ${rate(u.rate_bytes_per_second)}`} />
          </span>
        )}
      </div>

      <div className="dlr-stat dlr-limit">
        <span className="dlr-cap">Speed limit</span>
        <Select name="Speed limit" value={limitLabel(current)} items={limitItems} hideName className="dlr-limit-select" disabled={setLimit.isPending} />
      </div>

      <div className="dlr-stat">
        <span className="dlr-cap">Left</span>
        <span className="dlr-val" data-tone={left ? undefined : 'faint'}>{left ?? 'Nothing left'}</span>
      </div>

      {u.free_bytes != null && (
        <div className="dlr-stat" data-tone={tight ? 'warning' : undefined}>
          <span className="dlr-cap">Free space</span>
          <span className="dlr-val" title={tight ? `The downloads need ${bytes(u.remaining_bytes)} and the folder has ${bytes(u.free_bytes)} free.` : undefined}>
            {tight && <WarningIcon aria-hidden="true" />}
            {bytes(u.free_bytes)} free
          </span>
        </div>
      )}

      {end && <div className="dlr-end">{end}</div>}

      {asking === 'pause' && (
        <NumberDialog
          title="Pause the downloads"
          label="Pause for"
          unit="minutes"
          min={1}
          max={MAX_PAUSE_MINUTES}
          step={1}
          confirm="Pause"
          tooLow="Pause for at least 1 minute."
          tooHigh="Pause for 24 hours (1440 minutes) at most. Use Until I resume for longer."
          onClose={() => setAsking(null)}
          onSubmit={(minutes) => { setAsking(null); pauseFor(Math.round(minutes)) }}
        />
      )}
      {asking === 'limit' && (
        <NumberDialog
          title="Set a speed limit"
          label="Limit downloads to"
          unit="MB/s"
          initial={current == null ? undefined : current / MB}
          min={MIN_LIMIT_MB}
          max={MAX_LIMIT_MB}
          step={0.1}
          confirm="Set limit"
          tooLow={`Use ${MIN_LIMIT_MB} MB/s or more. For no limit, choose No limit.`}
          tooHigh="That is more than any connection gives."
          onClose={() => setAsking(null)}
          onSubmit={(mb) => { setAsking(null); limitTo(limitBytes(mb)) }}
        />
      )}
    </Surface>
  )
}
