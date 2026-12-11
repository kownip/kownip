import { useRef, useState, useSyncExternalStore, type CSSProperties, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react'
import { PlayerController } from '../controller/PlayerController'
import { fraction, stamp } from '../time'
import { RoomClock } from '../../lounge/RoomClock'

/** `disabled`: why the button is off; its tooltip says it. */
export function Btn({ label, onClick, className = '', ping, tip, disabled, on, children }: { label: string; onClick: () => void; className?: string; ping?: number; tip?: boolean; disabled?: string | false; on?: boolean; children: ReactNode }) {
  return (
    <button type="button" className={`kow-glass kow-glass--control pl-btn ${className}`} data-material="control" data-on={on || undefined} aria-label={label} title={disabled || (tip ? undefined : label)} disabled={!!disabled} onClick={onClick}>
      {/* Every use of the button (a click or its shortcut) replays a press: `ping` counts them. */}
      {ping === undefined ? children : <span key={ping} className="pl-ping" data-on={ping ? '' : undefined}>{children}</span>}
      {/* `tip`: the name in a tooltip of our own, below the button, shown at once on hover or keyboard focus. */}
      {tip && <span className="pl-tip" aria-hidden="true" data-material="tip">{label}</span>}
    </button>
  )
}

/** The seek bar and the times. `disabled`: why the bar is off. Apart from the player, so that only they draw again at each timeupdate. */
export function SeekBar({ controller, disabled, room }: { controller: PlayerController; disabled: string | false; room: boolean }) {
  const { time, length, buffered } = useSyncExternalStore(controller.subscribe, controller.timeline)
  const bar = useRef<HTMLDivElement>(null)
  const [scrub, setScrub] = useState<number>()
  const drag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (disabled) return
    const r = bar.current!.getBoundingClientRect()
    const f = fraction(e.clientX, r.left, r.width)
    setScrub(f)
    if (e.type === 'pointerup') { controller.seek(f * length, 'user'); setScrub(undefined) }
  }
  const shown = scrub !== undefined ? scrub * length : time
  const css = { '--played': `${length ? (shown / length) * 100 : 0}%`, '--loaded': `${length ? (buffered / length) * 100 : 0}%` } as CSSProperties
  return (
    <>
      <div ref={bar} className="pl-track" style={css} role="slider" tabIndex={0} aria-label="Seek" aria-disabled={!!disabled || undefined} title={disabled || undefined} aria-valuemin={0} aria-valuemax={Math.round(length)} aria-valuenow={Math.round(shown)}
        aria-valuetext={`${stamp(shown)} of ${stamp(length)}`}
        onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); drag(e) }} onPointerMove={(e) => { if (scrub !== undefined) drag(e) }} onPointerUp={drag}>
        <i className="pl-loaded" /><i className="pl-played" /><em />
      </div>
      <div className="pl-times"><span>{stamp(shown)}</span>{room && <RoomClock place="player" />}<span>−{stamp(Math.max(0, length - shown))}</span></div>
    </>
  )
}

/** The corner card's line of the time played. */
export function CornerLine({ controller }: { controller: PlayerController }) {
  const { time, length } = useSyncExternalStore(controller.subscribe, controller.timeline)
  return <div className="pl-corner-line" style={{ '--played': `${length ? (time / length) * 100 : 0}%` } as CSSProperties}><i /></div>
}
