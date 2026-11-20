// Pure reading of the room: who is who, and what each member's mark is.
import { stamp } from '../player/time'
import type { Id, Member, Room } from './protocol'

export const sameId = (a: Id | null | undefined, b: Id | null | undefined): boolean => a != null && b != null && String(a) === String(b)

export const findMe = (members: Member[], memberId: Id | null): Member | undefined => members.find((m) => sameId(m.id, memberId))

export const isHost = (room: Room, m: Member): boolean => sameId(m.user_id, room.host)
export const isActing = (room: Room, m: Member): boolean => sameId(m.id, room.acting_host)
/** The host, or the member acting for them while they are away: who may change the room. */
export const isHostLike = (room: Room, m: Member | undefined): boolean => !!m && (isHost(room, m) || isActing(room, m))

/** One entry per user: the host's connected device, else any device. */
export function hostOf(room: Room, members: Member[]): Member | undefined {
  const all = members.filter((m) => isHost(room, m))
  return all.find((m) => m.connected) ?? all[0]
}

/** Who takes the host role if the host leaves: the acting host, else the member who joined first (the list is in join order). */
export function successor(room: Room, members: Member[], me: Member | undefined): Member | undefined {
  const others = members.filter((m) => !me || m.user_id !== me.user_id)
  return others.find((m) => isActing(room, m)) ?? others[0]
}

/** What kind of mark a member carries, most important first. `sync` is no mark. */
export type MarkKind = 'offline' | 'cant_play' | 'joining' | 'catch_up' | 'waited' | 'behind' | 'sync'

export function markOf(m: Member, room: Room): MarkKind {
  if (!m.connected) return 'offline'
  if (m.cant_play) return 'cant_play'
  if (m.gate === 'joining') return 'joining'
  if (m.gate === 'catch_up') return 'catch_up'
  if (room.waiting_on.some((id) => sameId(id, m.id))) return 'waited'
  if (m.stalled) return 'behind'
  return 'sync'
}

export const MARK_LABEL: Record<MarkKind, string> = {
  offline: 'Offline',
  cant_play: "Can't play",
  joining: 'Catching up',
  catch_up: 'On their own',
  waited: 'Being waited for',
  behind: 'Behind',
  sync: 'In sync',
}

/** The room's position now, in seconds. */
export function positionNow(room: Room, serverNow: number): number {
  const ms = room.phase === 'playing' ? room.position_ms + Math.max(0, serverNow - room.anchor) : room.position_ms
  return ms / 1000
}

export function joinNames(names: string[]): string {
  if (names.length <= 1) return names[0] ?? ''
  if (names.length === 2) return `${names[0]} and ${names[1]}`
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
}

export const namesOf = (ids: Id[], members: Member[]): string[] =>
  ids.map((id) => members.find((m) => sameId(m.id, id))?.name).filter((n): n is string => !!n)

/** "Playing · 12:04", "Paused", "Waiting for Sam…". */
export function stateLine(room: Room, members: Member[], serverNow: number): string {
  if (room.phase === 'playing') return `Playing · ${stamp(positionNow(room, serverNow))}`
  if (room.phase === 'waiting') {
    const who = namesOf(room.waiting_on, members)
    return who.length ? `Waiting for ${joinNames(who)}…` : 'Waiting…'
  }
  if (room.phase === 'ended') return 'Ended'
  return 'Paused'
}

/** True when this member may play, pause and seek. */
export function canControl(room: Room | null, me: Member | undefined): boolean {
  if (!room) return true
  return room.settings.control !== 'host' || isHostLike(room, me)
}

/** What a join error code means for the person. */
export function joinErrorText(code: string): string {
  switch (code) {
    case 'need_code': return 'This room needs a code.'
    case 'need_share': return 'The host did not share this title with you.'
    case 'full': return 'This room is full.'
    case 'refused': return 'You cannot join this room.'
    case 'rate_limited': return 'Too many tries. Wait a minute.'
    case 'not_found': return 'No room has that code.'
    case 'user_in_room': return 'You are already in a room. Leave it first.'
    default: return 'Could not join the room.'
  }
}

/** Short lines for what changed between two member lists and two phases, for the player's notices. */
export function diffNotices(prev: Member[], next: Member[], before: Room['phase'] | null, after: Room['phase'] | null): string[] {
  const out: string[] = []
  const had = (list: Member[], m: Member) => list.some((p) => sameId(p.id, m.id))
  const joined = next.filter((m) => !had(prev, m)).map((m) => m.name)
  const left = prev.filter((m) => !had(next, m)).map((m) => m.name)
  if (prev.length && joined.length) out.push(`${joinNames(joined)} joined`)
  if (left.length) out.push(`${joinNames(left)} left`)
  if (before && after && before !== after) {
    if (after === 'waiting') out.push('Waiting for the room')
    else if (before === 'waiting' && after === 'playing') out.push('Playing again')
    else if (after === 'paused') out.push('Paused')
    else if (after === 'playing') out.push('Playing')
  }
  return out
}

export type PromptKind = 'share' | 'join' | 'drift'

/** Which prompts wait, in the order they are shown: what needs a decision from the host first, the drift question last. */
export function promptQueue(l: { sharePrompt: unknown; joinPrompt: unknown; drift: number | null }): PromptKind[] {
  const q: PromptKind[] = []
  if (l.sharePrompt) q.push('share')
  if (l.joinPrompt) q.push('join')
  if (l.drift !== null) q.push('drift')
  return q
}
