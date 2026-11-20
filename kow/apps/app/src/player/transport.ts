import { createContext } from 'react'
import { seekTo } from './time'

/** Who asked: the viewer (`user`) or the player itself (`auto`, for example the resume after the loading screen). */
export type Origin = 'user' | 'auto'

/** The way the player starts, stops and moves the picture. The player never calls these on the video element directly. */
export interface Transport {
  /** Returns the element's own `play()` promise, unchanged. */
  play(origin: Origin): Promise<void>
  pause(origin: Origin): void
  seek(seconds: number, origin: Origin): void
  /** Moves by `by` seconds, kept inside the video. Returns the new position. */
  skip(by: number, origin: Origin): number
}

export type TransportFactory = (video: () => HTMLVideoElement | null) => Transport

/** Drives the video element of this page. */
export const createLocalTransport: TransportFactory = (video) => {
  const el = () => video()!
  return {
    play: () => el().play(),
    pause: () => el().pause(),
    seek: (seconds) => { el().currentTime = seconds },
    skip: (by) => {
      const v = el()
      v.currentTime = seekTo(v.currentTime, by, v.duration)
      return v.currentTime
    },
  }
}

export const TransportContext = createContext<TransportFactory>(createLocalTransport)
