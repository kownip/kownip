// The stage: a box on a page (the Watch Together page) where the one player docks. The page renders a `StageSlot`; while a stream
// of the slot's title is open, the player draws itself over the slot instead of in the corner (`data-mode="stage"`).
// It is the same player, so the stream does not restart.
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import './stage.css'

export interface StageSlotInfo {
  el: HTMLElement
  /** The title the slot is for: only a stream of this title docks. Null: the slot has no title, nothing docks. */
  item: string | null
}

export interface StageApi {
  register(slot: StageSlotInfo | null): void
  /** The player is docked in the slot now. */
  docked: boolean
  /** The title of the slot the player knows: a play of it docks there. Null: no slot, or a slot with no title. */
  item: string | null
}

export const StageContext = createContext<StageApi>({ register: () => {}, docked: false, item: null })

export const useStage = () => useContext(StageContext)

/** The box where the player docks. `children` show while the player is not docked (a picture and a way to start). */
export function StageSlot({ item = null, className, children }: { item?: string | null; className?: string; children?: ReactNode }) {
  const { register, docked } = useStage()
  const [el, setEl] = useState<HTMLDivElement | null>(null)
  useEffect(() => {
    if (!el) return
    register({ el, item })
    return () => register(null)
  }, [el, item, register])
  return (
    <div ref={setEl} className={['stage-slot', className].filter(Boolean).join(' ')} data-material="panel" data-docked={docked || undefined}>
      {!docked && children}
    </div>
  )
}
