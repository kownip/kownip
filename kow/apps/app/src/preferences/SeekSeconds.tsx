import { Segmented } from '@kow/shared'
import { DEFAULT_SEEK_SECONDS, SEEK_SECONDS_OPTIONS, usePlaybackDoc } from './playbackDoc'

/** How many seconds the skip buttons and double-tap jump. */
export function SeekSecondsControl() {
  const { doc, loading, saving, save } = usePlaybackDoc()
  const value = doc?.seek_seconds ?? DEFAULT_SEEK_SECONDS
  return (
    <Segmented
      label="Seek interval"
      options={SEEK_SECONDS_OPTIONS.map((s) => `${s} s`)}
      value={`${value} s`}
      disabled={loading || saving}
      onChange={(next) => {
        const parsed = SEEK_SECONDS_OPTIONS.find((s) => `${s} s` === next)
        if (parsed !== undefined) save({ seekSeconds: parsed })
      }}
    />
  )
}
