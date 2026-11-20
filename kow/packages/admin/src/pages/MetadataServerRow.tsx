import { useEffect, useId, useRef, useState, type CSSProperties } from 'react'
import { DisclosureChevronIcon, Segmented } from '@kow/shared'
import type { ServerSetting, SettingValue } from '../api/client'
import { draftOf, OPTION_LABELS, settingLabel } from './settingsModel'

interface Choice {
  id: string
  name: string
  summary: string
  good: string
  limits: string
}

/** What each metadata server is good and bad at, in the order of the choice beside it. The chosen one is marked. */
const CHOICES: Choice[] = [
  {
    id: 'tmdb',
    name: 'TMDB',
    summary: 'Movies and series from The Movie Database.',
    good: 'Posters, backdrops, logos, cast, trailers and ratings, in many languages.',
    limits: 'Series have less detail than in TVDB. Episode order follows TMDB’s own numbering. That order can differ from the order a show aired in.',
  },
  {
    id: 'tvdb',
    name: 'TVDB',
    summary: 'Movies and series from TheTVDB.',
    good: 'Episode order, seasons and specials, numbered as fans number them. Artwork for each season.',
    limits: 'Movies have less data than in TMDB. Every request needs an API key.',
  },
  {
    id: 'hybrid',
    name: 'Hybrid',
    summary: 'Movies from TMDB, series from TVDB.',
    good: 'Each kind of title uses its own server.',
    limits: 'Both keys are required. A title is never looked up on the other server. If one key is missing, titles of that kind get no metadata until the key is added.',
  },
]

interface Props {
  setting: ServerSetting
  saving: boolean
  saved: boolean
  error?: string
  onSave: (key: string, value: SettingValue | null) => void
}

/** The Metadata Server choice. What each server is good at sits inside the row, folded away behind a chevron, with
    its first line half showing and fading out to say there is more. */
export function MetadataServerRow({ setting, saving, saved, error, onSave }: Props) {
  const labelId = useId()
  const moreId = useId()
  const value = draftOf(setting)
  const [open, setOpen] = useState(false)
  // The folded height is fixed; the open height is measured, since the text wraps differently at every width.
  const inner = useRef<HTMLDivElement>(null)
  const [full, setFull] = useState(0)
  useEffect(() => {
    const el = inner.current
    if (!el) return
    const measure = () => setFull(el.scrollHeight)
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const watch = new ResizeObserver(measure)
    watch.observe(el)
    return () => watch.disconnect()
  }, [])

  return (
    <li className="set-row set-provider" data-key={setting.key} data-writable={setting.writable || undefined}>
      <div className="set-text">
        <span className="set-name" id={labelId}>{settingLabel(setting.key)}</span>
        <span className="set-desc">{setting.description}</span>
        <span className="set-meta"><code>{setting.key}</code></span>
        {error && <span className="set-error" role="alert">{error}</span>}
      </div>
      <div className="set-control">
        <Segmented
          label={settingLabel(setting.key)}
          options={setting.options ?? CHOICES.map((c) => c.id)}
          labels={OPTION_LABELS[setting.key]}
          value={value}
          disabled={saving || !setting.writable}
          onChange={(next) => onSave(setting.key, next)}
        />
        <span className="set-stamp" role="status">{saved ? 'Saved' : ''}</span>
      </div>
      <div
        className="set-more"
        data-open={open}
        id={moreId}
        style={full ? ({ '--more-h': `${full}px` } as CSSProperties) : undefined}
      >
        <div className="set-more-inner" ref={inner} inert={!open}>
          <ul className="set-choices" aria-label="How each metadata server works">
            {CHOICES.map((c) => (
              <li key={c.id} className="set-choice" data-chosen={c.id === value || undefined}>
                <span className="set-namerow">
                  <span className="set-name">{c.name}</span>
                  {c.id === value && <span className="pill positive">In use</span>}
                </span>
                <span className="set-desc">{c.summary}</span>
                <span className="set-desc"><strong>Good at:</strong> {c.good}</span>
                <span className="set-desc"><strong>Keep in mind:</strong> {c.limits}</span>
              </li>
            ))}
          </ul>
        </div>
      </div>
      <button
        type="button"
        className="set-more-toggle"
        data-material="edge"
        aria-expanded={open}
        aria-controls={moreId}
        aria-label={open ? 'Hide how each server works' : 'Show how each server works'}
        onClick={() => setOpen((o) => !o)}
      >
        <DisclosureChevronIcon />
      </button>
    </li>
  )
}
