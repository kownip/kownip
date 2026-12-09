import { useLocation, useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { Frame } from '../search/SearchPages'
import { TitleDetail } from './TitleDetail'
import { TitleLoading } from './detail/TitleHeader'
import { titleQuery } from '../queries/titles'
import './TitlePages.css'

/** `#/title/:id`: a movie or series in a library the user can see; `?episode=` marks an episode of a series. */
export function TitlePage() {
  const { id = '' } = useParams()
  const arrival = useLocation().state as { collapseHero?: boolean } | null
  const startCollapsed = arrival?.collapseHero === true
  const res = useQuery(titleQuery(id))
  if (res.data) return <TitleDetail key={id} title={res.data} startCollapsed={startCollapsed && res.data.kind === 'series'} />
  if (!res.isError) return <TitleLoading id={id} collapsed={startCollapsed} />
  return (
    <Frame title="Title">
      <p className="tp-error" role="alert">This title could not be found.</p>
    </Frame>
  )
}
