import { request, useToast } from '@kow/shared'
import { rememberCardFocus, type Origin } from '../title/transition'
import { useLoadingId, usePlay } from '../player/context'
import type { Title } from './mock'

/** What playing a title plays: a movie itself, a continue-watching card the item it is on, any other series the
    episode moss says to watch next (`next_episode_id`). */
export function usePlayTitle() {
  const start = usePlay()
  const loadingId = useLoadingId()
  const toast = useToast()
  const play = async (t: Title, origin?: Origin, onNavigate?: () => void) => {
    try {
      const id = t.playId ?? (t.kind === 'movie' ? t.id : (await request<{ next_episode_id?: string }>(`/api/v1/series/${encodeURIComponent(t.id)}/progress`)).next_episode_id)
      if (!id) return toast('Nothing to play in this series yet.')
      start({ id, title: t.title, sub: t.resume?.label || undefined, onNavigate: origin ? () => rememberCardFocus(origin) : onNavigate })
    } catch {
      toast("Couldn't reach the server to start this.")
    }
  }
  return { play, loading: (t: Title) => loadingId === (t.playId ?? t.id) }
}
