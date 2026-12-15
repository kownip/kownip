import { useId, useMemo } from 'react'
import { CloseIcon, useNow } from '@kow/shared'
import { useInsightsLibrary, useInsightsPlayback } from '../../api/queries/insights'
import {
  CARD_ABOUT, CoverageBody, DecadesBody, FirstPlayBody, GenresBody, RatingsBody, ViewingTimeBody,
} from '../insights/cardBodies'
import { DEFAULT_RANGE, RANGE_LABEL, browserZone, filtersOf } from '../insights/insightsModel'
import { PIN_CARDS, usePins, type PinId } from '../insights/pins'
import { QueryBody, Widget } from './Widget'

/** The filters a pinned card reads: the default range of the Insights page, cut in the browser's time zone. */
function usePinnedFilters() {
  const now = useNow(60_000)
  return useMemo(() => filtersOf({ range: DEFAULT_RANGE }, now, null, null, browserZone()), [now])
}

function ViewingTimePinned() {
  const query = useInsightsPlayback(usePinnedFilters())
  return <QueryBody query={query} what="the viewing time card">{(data) => <ViewingTimeBody data={data} />}</QueryBody>
}

/** The pinned cards of the library tab share one call. */
function LibraryPinned({ id }: { id: Exclude<PinId, 'viewing-time'> }) {
  const query = useInsightsLibrary(usePinnedFilters())
  return (
    <QueryBody query={query} what={`the ${PIN_CARDS[id].title.toLowerCase()} card`}>
      {(data) => {
        switch (id) {
          case 'first-play': return <FirstPlayBody items={data.first_play} />
          case 'ratings': return <RatingsBody items={data.ratings} />
          case 'decades': return <DecadesBody items={data.decades} />
          case 'genres': return <GenresBody items={data.genres} />
          case 'coverage': return <CoverageBody items={data.coverage} />
        }
      }}
    </QueryBody>
  )
}

/** The cards pinned from Insights, in the order they were pinned, each as a half-width widget of the grid under a
    "Pinned from Insights" heading. Nothing is drawn while no card is pinned. The pins live in this browser (`pins.ts`);
    each widget has a button that removes its card. */
export function PinnedWidgets() {
  const { pins, remove } = usePins()
  const headingId = useId()
  if (pins.length === 0) return null
  return (
    <section className="dash-pinned" aria-labelledby={headingId}>
      <h2 id={headingId} className="dash-pinned-title">Pinned from Insights</h2>
      {pins.map((id) => {
        const { title, tab } = PIN_CARDS[id]
        const about = id === 'viewing-time' ? CARD_ABOUT[id](browserZone()) : CARD_ABOUT[id]()
        return (
          <Widget
            key={id}
            size="half"
            title={title}
            range={`last ${RANGE_LABEL[DEFAULT_RANGE]}`}
            to={`/insights?tab=${tab}`}
            picker={
              <button
                type="button"
                className="icon-btn dash-unpin"
                aria-label={`Remove ${title} from the dashboard`}
                title={`Remove ${title} from the dashboard`}
                onClick={() => remove(id)}
              >
                <CloseIcon />
              </button>
            }
          >
            <p className="dash-pinned-about">{about}</p>
            {id === 'viewing-time' ? <ViewingTimePinned /> : <LibraryPinned id={id} />}
          </Widget>
        )
      })}
    </section>
  )
}
