import { useEffect, useState, useSyncExternalStore, type CSSProperties } from 'react'
import { getConfig } from '../config'
import { useQuery } from '@tanstack/react-query'
import { serverInfoQuery } from '../api/queries/serverInfo'
import { imageSrcSet, withImageWidth } from '../api/images'
import forest from '../assets/signin/forest.webp'

/** The width from which the picture is a panel beside the form. Must match the media query in AuthCard.css. */
const PANEL_QUERY = '(min-width: 960px)'

/** The picture of the pre-app screens: the forest photo or library posters, as the Sign-in artwork setting says.
    Posters show in slanted strips (a tall strip shows enough of a poster to tell the title): from 960px 3 to 5 of them in a panel beside the form, below 960px 3 of them
    behind the form. The pictures load only after the page has loaded and at low priority, so they never hold up the
    form. Below 960px they load one after another, so the first strip shows soon on a slow connection. Each picture
    wipes in from the top when it has loaded. Pure decoration, so it is hidden from screen readers. A poster that
    fails to load puts the forest back. */
export function SigninArt() {
  // The page around the picture asks for the server info and decides what to show from the answer. The picture only reads it:
  // when the question failed, mounting the picture must not ask again, because asking puts the query back to pending,
  // the page then drops the picture, and the next mount asks again, without end.
  const info = useQuery({ ...serverInfoQuery(), retryOnMount: false })
  const [failed, setFailed] = useState(false)
  const panel = useSyncExternalStore(subscribePanel, () => window.matchMedia?.(PANEL_QUERY).matches ?? true, () => true)
  const pageLoaded = usePageLoaded()
  const signin = info.data?.signin
  const posters = (!failed && signin?.artwork === 'posters' ? signin.posters ?? [] : []).map((path) => `${getConfig().apiBase}${path}`)
  const ready = pageLoaded && !info.isPending
  const strips = panel ? posters : posters.slice(0, 3)
  // How many strips may load their picture. On phones the next one starts when the one before it is done.
  const [started, setStarted] = useState(1)
  const allowed = panel ? strips.length : started
  // A strip's picture is drawn 180% as wide as the strip (AuthCard.css): the strips share 128% of the panel (about 55% of
  // the window from 960px) or of the window, less their gaps.
  const sizes = `${Math.round(panel ? (0.555 * 1.28 * 1.8 * 100) / strips.length : (1.28 * 1.8 * 100) / 3)}vw`
  const next = (i: number) => setStarted((n) => Math.max(n, i + 2))
  return (
    <div className="auth-art" aria-hidden="true">
      {!ready ? null : posters.length >= 3 ? (
        <div className="auth-strips">
          {strips.map((src, i) => (
            <div key={src} className="auth-strip" style={{ '--i': panel ? i : 0 } as CSSProperties}>
              {i < allowed && <Picture src={src} sizes={sizes} onLoad={() => next(i)} onError={() => setFailed(true)} />}
            </div>
          ))}
        </div>
      ) : (
        <Picture src={forest} />
      )}
    </div>
  )
}

const subscribePanel = (notify: () => void) => {
  const list = window.matchMedia?.(PANEL_QUERY)
  list?.addEventListener('change', notify)
  return () => list?.removeEventListener('change', notify)
}

/** True once the window `load` event has fired: the scripts, styles and fonts of the form are in. */
function usePageLoaded(): boolean {
  const [loaded, setLoaded] = useState(() => document.readyState === 'complete')
  useEffect(() => {
    if (loaded) return
    const done = () => setLoaded(true)
    window.addEventListener('load', done, { once: true })
    return () => window.removeEventListener('load', done)
  }, [loaded])
  return loaded
}

/** One image that fades in once it has loaded, so a slow picture does not paint in from the top. */
function Picture({ src, sizes, onLoad, onError }: { src: string; sizes?: string; onLoad?: () => void; onError?: () => void }) {
  const [loaded, setLoaded] = useState(false)
  return (
    <img src={sizes ? withImageWidth(src, 960) : src} srcSet={sizes ? imageSrcSet(src) : undefined} sizes={sizes} alt="" decoding="async" fetchPriority="low" data-loaded={loaded || undefined}
      onLoad={() => { setLoaded(true); onLoad?.() }} onError={onError} />
  )
}
