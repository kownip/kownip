import { useState, type ReactNode } from 'react'
import { BookmarkIcon, ConfirmDialog, FileVideoIcon, HistoryIcon, SearchIcon, TrashIcon, WrenchIcon, useAuth, type MenuEntry } from '@kow/shared'
import './TitleActions.css'

export type TitleAction = 'files' | 'history' | 'monitoring' | 'edit' | 'delete'
type Entry = { id: TitleAction | 'search'; label: string; icon: ReactNode }

/** The admin actions in Sonarr's order and groups: search; the files and the history; monitoring, edit and delete.
    A divider goes between two groups. */
export function titleActionGroups(kind: 'movie' | 'series'): Entry[][] {
  return [
    [{ id: 'search', label: kind === 'series' ? 'Search Monitored' : 'Search Movie', icon: <SearchIcon /> }],
    [
      { id: 'files', label: kind === 'series' ? 'Manage Episodes' : 'Manage Files', icon: <FileVideoIcon /> },
      { id: 'history', label: 'History', icon: <HistoryIcon /> },
    ],
    [
      { id: 'monitoring', label: kind === 'series' ? 'Series Monitoring' : 'Monitoring', icon: <BookmarkIcon /> },
      { id: 'edit', label: 'Edit', icon: <WrenchIcon /> },
      { id: 'delete', label: 'Delete', icon: <TrashIcon /> },
    ],
  ]
}

interface TitleActionsProps {
  kind: 'movie' | 'series'
  /** Called with the chosen action. When it is not set, a placeholder dialog opens. */
  onAction?: (action: TitleAction) => void
  /** The actions that are built: each opens its dialog. They come before `onAction`. */
  open?: Partial<Record<TitleAction, () => void>>
  /** Called when the person confirms the search (Search Monitored, or Search Movie for a film). */
  onSearchMonitored?: () => void
  /** A series: how many episodes Search Monitored would look for, shown in its confirm. Leave unset while unknown. */
  wanted?: number
}

const useIsAdmin = () => {
  const { state } = useAuth()
  return state.status === 'signedIn' && state.user.is_admin
}

/** What a chosen action does: Search asks first, an action with no handler opens a placeholder dialog. `dialogs` must be
    rendered outside any element whose events should not see the dialog's (React events from a portal bubble up). */
function useTitleActionChoice({ kind, onAction, open, onSearchMonitored, wanted }: Pick<TitleActionsProps, 'kind' | 'onAction' | 'open' | 'onSearchMonitored' | 'wanted'>) {
  const [stub, setStub] = useState<string>()
  const [askSearch, setAskSearch] = useState(false)
  const choose = (entry: Entry) => {
    if (entry.id === 'search') setAskSearch(true)
    else if (open?.[entry.id]) open[entry.id]!()
    else if (onAction) onAction(entry.id)
    else setStub(entry.label)
  }
  const dialogs = (
    <>
      {stub && (
        <ConfirmDialog layer="page" title={stub} confirmLabel="OK" hideConfirm cancelLabel="Close" onConfirm={() => setStub(undefined)} onCancel={() => setStub(undefined)}>
          Coming soon.
        </ConfirmDialog>
      )}
      {askSearch && (
        <ConfirmDialog layer="page" title={kind === 'series' ? 'Search Monitored' : 'Search Movie'} confirmLabel="Search"
          onConfirm={() => { setAskSearch(false); onSearchMonitored?.() }} onCancel={() => setAskSearch(false)}>
          {kind === 'series' ? <>
            <p>Search for all the episodes that are monitored?</p>
            {wanted !== undefined && <p className="ta-count">{wanted === 1 ? '1 episode is wanted.' : `${wanted} episodes are wanted.`}</p>}
          </> : 'Search for this movie?'}
        </ConfirmDialog>
      )}
    </>
  )
  return { choose, dialogs }
}

/** The admin actions as entries for the title's More menu (the hero's, the collapsed header's and the phone's): each
    group after a divider (the caller drops the first one when the entries open the menu). For an administrator only: anyone else gets no entries. Render `dialogs` beside the menu. `searchExtras` go
    in the search group, after Search Monitored or Search Movie (a film's Manual Search). */
export function useTitleActionEntries({ searchExtras = [], ...props }: Pick<TitleActionsProps, 'kind' | 'onAction' | 'open' | 'onSearchMonitored' | 'wanted'> & { searchExtras?: MenuEntry[] }): { entries: MenuEntry[]; dialogs: ReactNode } {
  const admin = useIsAdmin()
  const { choose, dialogs } = useTitleActionChoice(props)
  if (!admin) return { entries: [], dialogs: null }
  const entries = titleActionGroups(props.kind).flatMap((group): MenuEntry[] => [
    'separator',
    ...group.map((entry) => ({ label: entry.label, icon: entry.icon, onSelect: () => choose(entry) })),
    ...(group.some((entry) => entry.id === 'search') ? searchExtras : []),
  ])
  return { entries, dialogs }
}
