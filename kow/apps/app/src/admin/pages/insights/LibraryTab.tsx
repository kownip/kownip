import { Tile } from '@kow/shared'
import { useInsightsLibrary } from '../../api/queries/insights'
import { BarList, ColumnChart } from '../../components/charts'
import { Rows } from '../../components/Rows'
import { formatBytes } from '../librariesModel'
import { Card, CardEmpty, Item, Kpis, Pair, TabBody, TitleLink, type TabProps } from './InsightsParts'
import { BUCKET_WORD, bucketNames, count, countTick, dateText, formatDuration, formatShare, plural, shareOf } from './insightsModel'

/** How the library grows and how much of it people watch. */
export function LibraryTab({ filters, all }: TabProps) {
  const query = useInsightsLibrary(filters)
  return (
    <TabBody query={query} what="the library figures" all={all}>
      {(data) => {
        const { summary, range } = data
        const names = bucketNames(range)
        const per = BUCKET_WORD[range.bucket].toLowerCase()
        return (
          <>
            <Kpis about="A title is a movie or a show. A show counts as played when any of its episodes was played.">
              <Tile label="Titles played" value={count(summary.titles_played)} note="With a play in this range" />
              <Tile label="Titles added" value={count(summary.added)} note={`${count(summary.added_played)} played since (${shareOf(summary.added_played, summary.added)})`} />
              <Tile
                label="Time to first play"
                value={summary.median_first_play_ms === null ? '—' : formatDuration(summary.median_first_play_ms)}
                note={summary.median_first_play_ms === null ? 'No title added in this range was played' : 'Median, for titles added in this range'}
              />
              <Tile
                label="Never started"
                value={count(summary.never_started)}
                note={range.history_since ? `No playback since ${dateText(range.history_since, range.tz)}` : 'No playback recorded yet'}
              />
            </Kpis>
            <Card title="Coverage" about="The share of each library's movies or shows that had a play in this range.">
              <BarList
                label="Share of each library played"
                max={1}
                items={data.coverage.map((l) => {
                  const share = l.titles > 0 ? l.played / l.titles : 0
                  return { key: l.id, name: l.name, detail: `${count(l.played)} of ${plural(l.titles, 'title', 'titles')} played`, value: share, display: formatShare(share) }
                })}
                empty="No library has titles yet."
              />
            </Card>
            <Pair>
              <Card title="Plays by genre" about="Plays in this range per genre, most first, at most 12. A play counts once for each genre of its title.">
                <BarList
                  label="Plays by genre"
                  ordered
                  items={data.genres.map((g) => ({ key: g.name, name: g.name, value: g.count, display: `${count(g.count)} ${g.count === 1 ? 'play' : 'plays'}` }))}
                  empty="Nobody played a title with a genre in this range."
                />
              </Card>
              <Card title="Titles added" about={`Movies and shows added to the library per ${per}. The tooltip and the table also give the episodes and the size of the video files added.`}>
                <ColumnChart
                  label={`Movies and shows added per ${per}`}
                  category={BUCKET_WORD[range.bucket]}
                  series={[{ id: 'movies', name: 'Movies', color: '1' }, { id: 'shows', name: 'Shows', color: '2' }]}
                  columns={data.added.map((b) => ({
                    key: b.start,
                    label: names.short(b.start),
                    long: names.long(b.start),
                    values: [b.movies, b.shows],
                    extra: [{ name: 'Episodes', value: count(b.episodes) }, { name: 'Size', value: formatBytes(b.bytes) }],
                  }))}
                  format={count}
                  tick={countTick}
                  empty="Nothing was added to the library in this range."
                />
              </Card>
            </Pair>
            <Card title="Newest unplayed" about="The 10 newest movies and shows that nobody has started.">
              {data.unplayed.length === 0 ? (
                <CardEmpty>Every title has been started at least once.</CardEmpty>
              ) : (
                <Rows label="Newest unplayed titles">
                  {data.unplayed.map((u) => (
                    <Item
                      key={`${u.title.kind}-${u.title.id}`}
                      name={<TitleLink title={u.title} />}
                      desc={u.title.kind === 'movie' ? 'Movie' : 'Show'}
                      end={<time className="ins-muted ins-value" dateTime={u.added_at}>Added {dateText(u.added_at)}</time>}
                    />
                  ))}
                </Rows>
              )}
            </Card>
          </>
        )
      }}
    </TabBody>
  )
}
