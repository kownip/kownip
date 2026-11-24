// A title at phone width: `#/title/:id` drawn as a near full-height bottom sheet over the page it was opened from, which
// stays mounted underneath at its scroll position (App.tsx keeps rendering it). On a direct load Home is underneath.
import { createContext, useContext } from 'react'
import { useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { Drawer } from '@kow/shared'
import { TitlePage } from './TitlePages'
import { arrivedByCard } from './transition'
import { loadTitle } from './prefetch'
import { demoTitle } from './demo'
import './TitleSheet.css'

/** True inside the title sheet: the page draws no top bar, and leaves the scroll to the sheet. */
const InSheet = createContext(false)
export const useInTitleSheet = () => useContext(InSheet)

/** The sheet: no grab bar and no title row, only a round X over the backdrop. It closes by the X, a swipe down from
    the top of the content, Escape, the backdrop, or Back. The episode sheet opens over it. */
export function TitleSheet({ onClose }: { onClose: () => void }) {
  const { id = '' } = useParams()
  const res = useQuery({ queryKey: ['title', id], queryFn: () => loadTitle(id), initialData: demoTitle(id), retry: false })
  const name = res.data ? (res.data.kind === 'movie' ? res.data.movie.title : res.data.series.title) : 'Title'
  // A card that grows into the sheet's picture is the motion: the sheet does not slide in as well.
  return (
    <Drawer variant="bottom" size="tall" head="float" enter={!arrivedByCard()} title={name} onClose={onClose} className="td-sheet-page">
      <InSheet.Provider value={true}><TitlePage /></InSheet.Provider>
    </Drawer>
  )
}
