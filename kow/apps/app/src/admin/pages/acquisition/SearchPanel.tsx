import '../AcquisitionDownloads.css'
import { useState, type FormEvent } from 'react'
import { ApiError, InfoIcon, SearchIcon, Segmented, Select, Surface, TextInput, useErrorToast, useToast } from '@kow/shared'
import { Link } from '../../router'
import { useGrab, useSearchReleases, type FoundRelease, type ReleaseSearchInput } from '../../api/queries/indexers'
import { indexerErrorText, skippedText } from '../../../queries/releases'
import { useQualityProfiles } from '../../api/queries/qualities'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { useTablePrefs } from '../../components/tablePrefs'
import { useQualityName } from '../../../title/qualityNames'
import { byName } from '../acquisitionModel'
import { SEARCH_TABLE } from './tables'
import { bytes, when } from './queueModel'

// --- release search ---------------------------------------------------------------

type SearchColumn = 'title' | 'indexer' | 'quality' | 'size' | 'age' | 'peers' | 'score' | 'verdict' | 'grab'

/** Search every indexer enabled for interactive search, see each release with its verdict, and grab one. */
export function SearchPanel() {
  const qualityName = useQualityName()
  const toast = useToast()
  const showError = useErrorToast()
  const profilesQ = useQualityProfiles()
  const search = useSearchReleases()
  const grab = useGrab()
  const prefs = useTablePrefs(SEARCH_TABLE, [])
  const profiles = byName(profilesQ.data?.items ?? [])
  const [kind, setKind] = useState<ReleaseSearchInput['kind']>('movie')
  const [title, setTitle] = useState('')
  const [year, setYear] = useState('')
  const [season, setSeason] = useState('')
  const [episode, setEpisode] = useState('')
  const [imdb, setImdb] = useState('')
  const [profile, setProfile] = useState('')
  const [error, setError] = useState<string>()
  const profileId = profile || profiles[0]?.id || ''
  const result = search.data

  const run = (event?: FormEvent, refresh = false) => {
    event?.preventDefault()
    setError(undefined)
    const input: ReleaseSearchInput = {
      kind,
      refresh,
      profile_id: profileId,
      anime: false,
      title: title.trim(),
      ...(year ? { year: Number(year) } : {}),
      ...(imdb.trim() ? { imdb_id: imdb.trim() } : {}),
      ...(kind === 'episode' && season ? { season: Number(season) } : {}),
      ...(kind === 'episode' && episode ? { episode: Number(episode) } : {}),
    }
    search.mutate(input, { onError: (e) => setError(e instanceof ApiError ? e.message : 'The search failed.') })
  }

  const send = (release: FoundRelease) =>
    grab.mutate(
      {
        indexer_id: release.indexer_id,
        title: release.title,
        guid: release.guid,
        protocol: release.protocol,
        ...(release.download_url ? { download_url: release.download_url } : {}),
        ...(release.magnet_url ? { magnet_url: release.magnet_url } : {}),
        ...(release.info_hash ? { info_hash: release.info_hash } : {}),
        ...(release.size != null ? { size: release.size } : {}),
        quality: release.quality,
      },
      { onSuccess: (made) => toast(`Sent ${made.release_title} to ${made.client_name}.`), onError: (e) => (e instanceof ApiError && e.code === 'grab_exists' ? toast('This release is already being downloaded.') : showError(e, "Couldn't grab the release")) },
    )

  const columns: DataTableColumn<FoundRelease, SearchColumn>[] = [
    { id: 'title', header: 'Release', render: (r) => r.title, sortValue: (r) => r.title, defaultWidth: 420 },
    { id: 'indexer', header: 'Indexer', render: (r) => r.indexer_name, sortValue: (r) => r.indexer_name },
    { id: 'quality', header: 'Quality', render: (r) => qualityName(r.quality), sortValue: (r) => r.quality },
    { id: 'size', header: 'Size', numeric: true, render: (r) => bytes(r.size), sortValue: (r) => r.size ?? 0 },
    { id: 'age', header: 'Age', numeric: true, render: (r) => (r.age_minutes != null ? `${Math.round(r.age_minutes / 1440)} d` : ''), sortValue: (r) => r.age_minutes ?? 0 },
    { id: 'peers', header: 'Seeders', numeric: true, render: (r) => (r.seeders != null ? String(r.seeders) : ''), sortValue: (r) => r.seeders ?? -1 },
    { id: 'score', header: 'Score', numeric: true, render: (r) => String(r.score), sortValue: (r) => r.score },
    {
      id: 'verdict',
      header: 'Verdict',
      render: (r) => (r.accepted ? `Rank ${r.rank}` : r.rejections.map((x) => x.text).join(' ')),
      cellTitle: (r) => (r.accepted ? undefined : r.rejections.map((x) => x.code).join(', ')),
      sortValue: (r) => (r.rank ?? 10_000),
      defaultWidth: 280,
    },
    {
      id: 'grab',
      header: 'Grab',
      headerHidden: true,
      render: (r) => (
        <button type="button" className="btn text" disabled={grab.isPending} onClick={() => send(r)} aria-label={`Grab ${r.title}`}>
          Grab
        </button>
      ),
    },
  ]

  return (
    <div className="acq-search">
      <Surface variant="panel" className="acq-search-panel">
        <form className="acq-search-form" onSubmit={run} aria-label="Search for releases">
          <div className="acq-search-top">
            <Segmented
              label="Kind"
              options={['movie', 'episode', 'text']}
              labels={{ movie: 'Film', episode: 'Episode', text: 'Text' }}
              value={kind}
              onChange={(v) => setKind(v as ReleaseSearchInput['kind'])}
            />
            <Select
              name="Quality profile"
              value={profiles.find((p) => p.id === profileId)?.name ?? 'None'}
              items={profiles.map((p) => ({ label: p.name, checked: p.id === profileId, onSelect: () => setProfile(p.id) }))}
            />
          </div>
          <div className="acq-search-row">
            <div className="acq-search-query">
              <SearchIcon />
              <TextInput aria-label="Title" placeholder={kind === 'text' ? 'Search text' : 'Title'} value={title} onChange={(e) => setTitle(e.target.value)} />
            </div>
            {kind === 'movie' && <TextInput className="acq-search-short" aria-label="Year" placeholder="Year" inputMode="numeric" value={year} onChange={(e) => setYear(e.target.value)} />}
            {kind === 'episode' && (
              <>
                <TextInput className="acq-search-short" aria-label="Season" placeholder="Season" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} />
                <TextInput className="acq-search-short" aria-label="Episode" placeholder="Episode" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} />
              </>
            )}
            {kind !== 'text' && <TextInput className="acq-search-id" aria-label="IMDb id" placeholder="IMDb id" value={imdb} onChange={(e) => setImdb(e.target.value)} />}
            <button className="btn primary acq-search-go" type="submit" disabled={search.isPending || !profileId || (!title.trim() && !imdb.trim())}>
              {search.isPending ? 'Searching…' : 'Search'}
            </button>
          </div>
        </form>
        {profiles.length === 0 && !profilesQ.isPending && (
          <p className="acq-search-note">
            <InfoIcon />
            <span>Add a quality profile first: it decides which releases are accepted.</span>
            <Link to="/releases/profiles">Open Profiles</Link>
          </p>
        )}
      </Surface>
      {error && <p className="form-error" role="alert">{error}</p>}
      {result && (
        <>
          <p className="acq-help" role="status">
            {result.indexers_asked === 0
              ? 'No indexer is enabled for interactive search.'
              : `${result.releases.filter((r) => r.accepted).length} accepted of ${result.releases.length} releases from ${result.indexers_asked} indexers.`}
          </p>
          {result.indexer_errors.map((e) => (
            <p key={e.indexer_id} className="form-error" role="alert">{e.indexer_name}: {indexerErrorText(e)}</p>
          ))}
          {result.indexers_skipped.map((s) => (
            <p key={s.indexer_id} className="acq-help">
              {s.indexer_name} was not asked: {skippedText(s)}{s.until ? `, until ${when(s.until)}` : ''}.
            </p>
          ))}
          {result.indexers_cached.length > 0 && (
            <p className="acq-help acq-cached">
              <span>
                Saved results from {result.indexers_cached.map((c) => `${c.indexer_name} (${when(c.fetched_at)})`).join(', ')}.
              </span>
              <button type="button" className="btn text" disabled={search.isPending} onClick={() => run(undefined, true)}>Ask again</button>
            </p>
          )}
          {result.releases.length > 0 && (
            <DataTable
              rows={result.releases}
              columns={columns}
              rowKey={(r) => `${r.indexer_id}:${r.guid}`}
              label="Releases"
              prefs={prefs}
              pageSize={50}
              rowClassName={(r) => (r.accepted ? undefined : 'acq-refused')}
            />
          )}
        </>
      )}
    </div>
  )
}
