import { createContext, useContext } from 'react'

/** Start playing something. With a stream already in the corner it swaps that stream and stays in the corner; with
    nothing playing (or the player page open) it opens the player page. `startMs` is where to begin. */
export type PlayFn = (item: { id: string; title: string; sub?: string; startMs?: number }) => void

export const PlayContext = createContext<PlayFn>(() => {})

export const usePlay = () => useContext(PlayContext)
