import { useCallback } from 'react'
import { useSearchParams } from 'react-router'

/** The open tab of a page that keeps it in the address (`?tab=video`, or `?tab=general&sub=network` with a sub tab), for SettingsTabs. `tab` and
    `sub` are what the address says (null when it says nothing; the page picks its first tab). `onChange` writes the
    choice in place of the current entry, so the back button leaves the page instead of stepping through its tabs.
    Choosing a main tab drops the sub tab, so that tab opens on its first one. Other parameters are kept. */
export function useQueryTabs(tabKey: string, subKey?: string) {
  const [params, setParams] = useSearchParams()
  const onChange = useCallback((tab: string, sub?: string) => setParams((p) => {
    const next = new URLSearchParams(p)
    next.set(tabKey, tab)
    if (subKey) {
      if (sub) next.set(subKey, sub)
      else next.delete(subKey)
    }
    return next
  }, { replace: true }), [setParams, tabKey, subKey])
  return { tab: params.get(tabKey), sub: subKey ? params.get(subKey) : null, onChange }
}
