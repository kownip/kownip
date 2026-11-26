import { useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { BookmarkIcon, ConfirmDialog, FileVideoIcon, GridIcon, HistoryIcon, SearchIcon, TrashIcon, WrenchIcon, isKeyboardInput, useAuth, type MenuEntry } from '@kow/shared'
import './TitleActions.css'

export type TitleAction = 'files' | 'history' | 'monitoring' | 'edit' | 'delete'
type Entry = { id: TitleAction | 'search'; label: string; icon: ReactNode }

/** In the compact header, the row folds this long after the pointer leaves it. Coming back in time keeps it open. */
export const FOLD_DELAY_MS = 300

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
  /** `hero`: a click unfolds the row. `compact`: the collapsed header, where hover or keyboard focus unfolds it and a tap toggles it. */
  mode: 'hero' | 'compact'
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

/** The same actions as the nine-dot button, as entries for the phone's More menu: after a divider, with a divider between
    groups. For an administrator only: anyone else gets no entries. Render `dialogs` beside the menu. `searchExtras` go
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

/** The nine-dot button of a title page, for an administrator only. It unfolds a row of labelled actions to its left. */
export function TitleActions(props: TitleActionsProps) {
  if (!useIsAdmin()) return null
  return <TitleActionsMenu {...props} />
}

function TitleActionsMenu({ kind, mode, onAction, open: openAction, onSearchMonitored, wanted }: TitleActionsProps) {
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState(0)
  const { choose: run, dialogs } = useTitleActionChoice({ kind, onAction, open: openAction, onSearchMonitored, wanted })
  const wrap = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const items = useRef<Array<HTMLButtonElement | null>>([])
  const foldTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  const pendingFocus = useRef<number | undefined>(undefined)
  const lastPointer = useRef<string>('')
  const rowId = useId()
  const groups = titleActionGroups(kind)
  const entries = groups.flat()
  const last = entries.length - 1

  const cancelFold = () => {
    clearTimeout(foldTimer.current)
    foldTimer.current = undefined
  }
  /** Folds the row. Focus in the row moves to the nine-dot button, because a folded action cannot hold it. */
  const fold = (refocus = false) => {
    cancelFold()
    setOpen(false)
    const focused = document.activeElement
    if (refocus || (focused instanceof Node && focused !== trigger.current && wrap.current?.contains(focused))) trigger.current?.focus({ preventScroll: true })
  }
  const unfold = (focus?: number) => {
    cancelFold()
    if (focus !== undefined) {
      setActive(focus)
      if (open) items.current[focus]?.focus()
      else pendingFocus.current = focus
    }
    setOpen(true)
  }

  // An action can take focus only after the row has lost `inert`, which happens in this render.
  useEffect(() => {
    if (!open || pendingFocus.current === undefined) return
    items.current[pendingFocus.current]?.focus()
    pendingFocus.current = undefined
  }, [open])

  // While open: a press outside folds the row, and so does Escape (focus inside goes back to the nine-dot button).
  useEffect(() => {
    if (!open) return
    const onPointer = (event: PointerEvent) => {
      if (event.target instanceof Node && wrap.current?.contains(event.target)) return
      fold()
    }
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing) return
      event.preventDefault()
      fold()
    }
    document.addEventListener('pointerdown', onPointer, true)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('pointerdown', onPointer, true)
      document.removeEventListener('keydown', onKey)
    }
  })
  useEffect(() => () => clearTimeout(foldTimer.current), [])

  const choose = (entry: Entry) => {
    fold(true)
    run(entry)
  }

  // Left and Right move through the actions and then to the nine-dot button, which is last, as on the screen.
  const onRowKey = (event: KeyboardEvent<HTMLDivElement>, at: number) => {
    const to = event.key === 'ArrowLeft' ? at - 1 : event.key === 'ArrowRight' ? at + 1 : event.key === 'Home' ? 0 : event.key === 'End' ? last : undefined
    if (to === undefined) return
    event.preventDefault()
    if (to > last) { trigger.current?.focus(); return }
    const next = Math.max(0, to)
    setActive(next)
    items.current[next]?.focus()
  }
  const onTriggerKey = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === 'ArrowLeft') { event.preventDefault(); unfold(last) }
    else if (event.key === 'End' && open) { event.preventDefault(); unfold(last) }
    else if (event.key === 'Home' && open) { event.preventDefault(); unfold(0) }
  }

  const hover = mode === 'compact'
  let index = -1
  const slot = (i: number) => ({ '--ta-i': last - i, '--ta-last': last } as CSSProperties)
  const button = (entry: Entry) => {
    const i = ++index
    return (
      <button key={entry.id} ref={(el) => { items.current[i] = el }} type="button" className="btn ta-act" data-material="control"
        tabIndex={i === active ? 0 : -1} style={slot(i)} onFocus={() => setActive(i)} onClick={() => choose(entry)}>
        {entry.icon}<span className="ta-label">{entry.label}</span>
      </button>
    )
  }

  return (
    <>
    <div ref={wrap} className="ta" data-mode={mode}
      onPointerEnter={(event) => { if (hover && event.pointerType === 'mouse') unfold() }}
      onPointerLeave={(event) => {
        if (!hover || event.pointerType !== 'mouse' || !open) return
        cancelFold()
        foldTimer.current = setTimeout(() => fold(), FOLD_DELAY_MS)
      }}
      onFocus={(event) => { if (hover && (event.target as Element) === trigger.current && isKeyboardInput()) unfold() }}
      onBlur={(event) => { if (open && !(event.relatedTarget instanceof Node && wrap.current?.contains(event.relatedTarget))) fold() }}
    >
      <div id={rowId} className="ta-row" role="toolbar" aria-label="Title actions" data-open={open || undefined} inert={!open}
        onKeyDown={(event) => {
          const at = items.current.findIndex((el) => el === document.activeElement)
          if (at >= 0) onRowKey(event, at)
        }}>
        {groups.map((group, g) => [
          g > 0 && <i key={`divider-${g}`} className="ta-divider" aria-hidden="true" style={slot(index + 1)} />,
          ...group.map(button),
        ])}
      </div>
      <button ref={trigger} type="button" className={`btn ta-trigger${mode === 'hero' ? ' hero-btn hero-icon' : ''}`} data-material="control"
        aria-label="Title actions" aria-expanded={open} aria-controls={rowId}
        onPointerDown={(event) => { lastPointer.current = event.pointerType }}
        onKeyDown={onTriggerKey}
        onClick={(event) => {
          const keyboard = event.detail === 0
          // With a mouse the compact row follows the hover, so a click there only keeps it open.
          if (hover && !keyboard && lastPointer.current === 'mouse') { unfold(); return }
          if (keyboard) {
            if (!open) unfold(0)
            else if (hover) unfold(0)
            else fold()
            return
          }
          if (open) fold()
          else unfold()
        }}>
        <GridIcon />
      </button>
    </div>
    {/* Outside the wrapper: React events from a portal bubble up the component tree, and the dialog must not unfold the row. */}
    {dialogs}
    </>
  )
}
