import { Surface } from '@kow/shared'
import { useTranscodeHardware } from '../api/hooks'
import type { TranscodeBackend } from '../api/client'
import { usableBackends } from './hardwareModel'

const REASON: Record<string, string> = {
  encoder_missing: 'ffmpeg has no encoder for it',
  device_missing: 'no device found',
  permission_denied: 'no permission to use the device',
  driver_error: 'the driver refused the test encode',
  session_limit: 'the device is out of sessions',
  grid_failed: 'its segments do not line up',
  timeout: 'the test encode timed out',
  unknown: 'failed for an unknown reason',
}

function Row({ backend, active }: { backend: TranscodeBackend; active: boolean }) {
  const ok = backend.usable
  return (
    <li className="hw-row" data-usable={ok}>
      <div className="hw-main">
        <span className="hw-name">{backend.name}</span>
        {active && <span className="pill positive">In use</span>}
        {backend.experimental && <span className="pill warning" title="The project has not verified this backend on real hardware.">Experimental</span>}
      </div>
      {ok ? (
        <span className="hw-facts">
          {backend.codecs.join(', ')} · {backend.speed.toFixed(1)}× realtime · first segment {backend.first_segment.toFixed(1)} s
        </span>
      ) : (
        <span className="hw-facts hw-bad">
          {REASON[backend.reason ?? ''] ?? backend.reason ?? 'not usable'}
          {backend.detail && <code title={backend.detail}>{backend.detail}</code>}
        </span>
      )}
    </li>
  )
}

/** What vod's probe found about this machine, with a suggestion on what to do about it. */
export function HardwareReport({ watching }: { watching: boolean }) {
  const q = useTranscodeHardware(true, watching)
  const body = q.data

  let note: string | undefined
  if (q.isPending) note = 'Checking this machine…'
  else if (q.isError || !body) note = "Couldn't read the encoder report from kownip."
  else if (!body.enabled) note = 'Transcoding is off, so there is nothing to probe.'
  else if (body.backends.length === 0) note = 'Probing this machine. This takes a few seconds after kownip starts.'

  const found = usableBackends(body?.backends)
  return (
    <Surface variant="panel" className="set-panel hw-report" aria-label="Encoders found">
      <div className="hw-head">
        <h4>Encoders Found</h4>
      </div>
      {note ? <p className="hw-note" role="status">{note}</p> : (
        <>
          <p className="hw-note">
            {found.length === 0
              ? 'No hardware encoder is usable on this machine.'
              : `${found.length === 1 ? 'One hardware encoder is' : `${found.length} hardware encoders are`} usable on this machine: ${found.map((b) => b.name).join(', ')}.`}
            {' '}{body?.active ? `New streams encode with ${body.active}.` : 'New streams encode in software.'}
          </p>
          <ul className="hw-rows">
            {body?.backends.map((b) => <Row key={b.name} backend={b} active={b.name === body.active} />)}
          </ul>
        </>
      )}
    </Surface>
  )
}
