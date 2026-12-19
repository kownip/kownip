// The mark of the player's Watch Party chip: what the room does now. It shows the state; it is not a button.
import type { Room } from './protocol'
import './RoomStateIcon.css'

type Phase = Room['phase']

/** The state in words, for the chip's name. */
export const PHASE_NAME: Record<Phase, string> = { playing: 'playing', paused: 'paused', waiting: 'waiting', ended: 'ended', idle: 'no title' }

/** Play while the room plays, pause while it does not. Two pieces make both shapes: the halves of the triangle become the two
    bars, and back. Waiting for a member: the bars pulse. No title, or ended: the bars are dim. */
export function RoomStateIcon({ phase }: { phase: Phase }) {
  return <span className="wp-state-icon" data-phase={phase} aria-hidden="true"><i /><i /></span>
}
