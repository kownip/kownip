import { useState, type CSSProperties } from 'react'
import { getConfig } from '../config'
import { useServerInfo } from '../api/passkeys'
import forest from '../assets/signin/forest.webp'

/** The picture beside the pre-app screens: the forest photo, or 3 to 5 library backdrops in slanted strips, as the
    Sign-in artwork setting says. Pure decoration, so it is hidden from screen readers. A backdrop that fails to load
    puts the forest back. On phones CSS hides the whole panel. */
export function SigninArt() {
  const info = useServerInfo()
  const [failed, setFailed] = useState(false)
  const signin = info.data?.signin
  const backdrops = !failed && signin?.artwork === 'backdrops' ? signin.backdrops ?? [] : []
  return (
    <div className="auth-art" aria-hidden="true">
      {info.isPending ? null : backdrops.length >= 3 ? (
        <div className="auth-strips">
          {backdrops.map((path, i) => (
            <div key={path} className="auth-strip" style={{ '--i': i } as CSSProperties}>
              <Picture src={`${getConfig().apiBase}${path}`} onError={() => setFailed(true)} />
            </div>
          ))}
        </div>
      ) : (
        <Picture src={forest} />
      )}
    </div>
  )
}

/** One image that fades in once it has loaded, so a slow picture does not paint in from the top. */
function Picture({ src, onError }: { src: string; onError?: () => void }) {
  const [loaded, setLoaded] = useState(false)
  return <img src={src} alt="" decoding="async" data-loaded={loaded || undefined} onLoad={() => setLoaded(true)} onError={onError} />
}
