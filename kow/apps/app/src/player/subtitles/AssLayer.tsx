import { useEffect, type RefObject } from 'react'
import JASSUB from 'jassub'
// Vite does not follow the `new URL(..., import.meta.url)` defaults inside the package, so each file is handed over by name.
import workerUrl from 'jassub/dist/worker/worker.js?worker&url'
import wasmUrl from 'jassub/dist/wasm/jassub-worker.wasm?url'
import modernWasmUrl from 'jassub/dist/wasm/jassub-worker-modern.wasm?url'
import wasmWorkerUrl from 'jassub/dist/wasm/jassub-worker.js?url'
import modernWasmWorkerUrl from 'jassub/dist/wasm/jassub-worker-modern.js?url'
import defaultFontUrl from 'jassub/dist/default.woff2?url'
import { attachmentFonts, folderOf } from './fonts'

interface AssLayerProps {
  video: RefObject<HTMLVideoElement | null>
  /** The `.ass` document, absolute. */
  url: string
  /** The file could not be drawn (no WebAssembly, or the document would not load). */
  onFail: () => void
}

/** The file's own look: libass draws the document over the picture, with the fonts the file carries. The canvas is put next
    to the video by JASSUB and follows its box, so it sits under the controls that come after it. */
export default function AssLayer({ video, url, onFail }: AssLayerProps) {
  useEffect(() => {
    const el = video.current
    if (!el) return
    const abort = new AbortController()
    let jassub: JASSUB | undefined
    let gone = false
    void (async () => {
      const fonts = await attachmentFonts(folderOf(url), abort.signal)
      if (gone) return
      try {
        jassub = new JASSUB({
          video: el,
          subUrl: new URL(url, document.baseURI).href, // the worker resolves a relative one against itself
          fonts,
          availableFonts: { 'liberation sans': defaultFontUrl },
          workerUrl,
          wasmUrl,
          modernWasmUrl,
          wasmWorkerUrl,
          modernWasmWorkerUrl,
          queryFonts: 'local',
        })
        await jassub.ready
      } catch {
        if (!gone) onFail()
      }
    })()
    return () => {
      gone = true
      abort.abort()
      void jassub?.destroy().catch(() => {})
    }
  }, [video, url]) // eslint-disable-line react-hooks/exhaustive-deps -- onFail only sets state
  return null
}
