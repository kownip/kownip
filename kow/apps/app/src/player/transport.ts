import { createContext } from 'react'

/** Who asked: the viewer (`user`) or the player itself (`auto`, for example the resume after the loading screen). */
export type Origin = 'user' | 'auto'

/** A Watch Together room that drives the player: it moves the element itself, and the viewer's commands go to it first. */
export interface RoomSync {
  /** Gives the room the element to drive; a getter that returns null takes it away. */
  attach(getVideo: () => HTMLVideoElement | null): void
  userPlay(): Promise<void>
  userPause(): void
  userSeek(seconds: number): void
  /** Moves by `by` seconds, kept inside the video. Returns the new position. */
  userSkip(by: number): number
}

/** The room of this page, or null: the player plays on its own. */
export const SyncContext = createContext<RoomSync | null>(null)
