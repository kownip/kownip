import { useCallback, useEffect } from 'react'
import { useSearchParams } from 'react-router'

/** A link from search names a setting (`?setting=sub-style`). Give this the `id` of the SettingsRow it names, once that
    row is on the page: the row scrolls to the middle of the screen. `find` is the stable lookup a Spotlight takes, and
    `close` drops `setting` from the address. Call it in a component that is drawn with the row, so the row exists
    when it runs. */
export function useSettingSpotlight(target: string | null | undefined) {
  const [, setParams] = useSearchParams()
  const find = useCallback(
    () => (target ? Array.from(document.querySelectorAll<HTMLElement>('[data-setting]')).find((el) => el.dataset.setting === target) ?? null : null),
    [target],
  )
  useEffect(() => { find()?.scrollIntoView?.({ block: 'center' }) }, [find])
  const close = useCallback(() => setParams((p) => {
    const next = new URLSearchParams(p)
    next.delete('setting')
    return next
  }, { replace: true }), [setParams])
  return { find, close }
}
