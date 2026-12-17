import { useCallback } from 'react'
import { useSearchParams } from 'react-router'
import { downloaderPath } from '../../../components/navItems'
import { SECTION_LABELS, type SectionId } from '../flavours'

const isSection = (value: string | null): value is SectionId => value != null && value in SECTION_LABELS

/** The address of a downloader's settings, for a page that sends someone there: `account` is an account's id, or `new`
    for the form that adds one. */
export function settingsPath(client: string, section: SectionId, account?: string): string {
  const params = new URLSearchParams({ settings: section })
  if (account) params.set('account', account)
  return `${downloaderPath(client)}?${params}`
}

/** The settings dialog of a downloader's page is open while the address says `?settings=<section>`; `&account=<id>` (or
    `new`) opens that account's form in the Accounts section. The dialog changes the address in place, so Back leaves
    the page. */
export function useSettingsLink() {
  const [params, setParams] = useSearchParams()
  const raw = params.get('settings')
  const update = useCallback((change: (next: URLSearchParams) => void) => setParams((p) => {
    const next = new URLSearchParams(p)
    change(next)
    return next
  }, { replace: true }), [setParams])
  return {
    section: isSection(raw) ? raw : null,
    account: params.get('account'),
    /** Opens the dialog on `to`, or moves it to that section. */
    open: useCallback((to: SectionId = 'general') => update((p) => { p.set('settings', to); p.delete('account') }), [update]),
    /** Opens the form of an account, or of a new one (`new`); `null` goes back to the list. */
    editAccount: useCallback((id: string | null) => update((p) => {
      p.set('settings', 'accounts')
      if (id) p.set('account', id)
      else p.delete('account')
    }), [update]),
    close: useCallback(() => update((p) => { p.delete('settings'); p.delete('account') }), [update]),
  }
}
