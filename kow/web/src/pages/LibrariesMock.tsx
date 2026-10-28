import { useEffect, useMemo, useState } from 'react'
import { ChevronIcon, GearIcon } from '../components/icons'
import { Menu } from '../components/Menu'
import { Panel } from '../components/Panel'
import { mockMessage, useToast } from '../hooks/useToast'
import { scanAll, useMockStore, type LibraryKind } from '../mock/libraryStore'
import { LibraryDrawer, SettingsDrawer } from './LibraryDrawers'
import { LibraryTable } from './LibraryTable'
import './pages.css'
import './Libraries.css'
import './LibrariesMock.css'

const SHORTCUTS = 'Press / to search. Press Escape to close a menu or leave the search field.'
const BANNER = 'Counts, sizes, queued state and settings are mock data. moss does not provide them yet.'

type Layout = 'stacked' | 'tabs'
interface OpenLibrary {
  id: string
  section?: 'edit' | 'remove'
}

function useNow(everyMs = 30000) {
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), everyMs)
    return () => clearInterval(t)
  }, [everyMs])
  return now
}

function NoteIcon() {
  return (
    <svg viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="7" cy="7" r="5.5" />
      <path d="M7 6.4v3.2M7 4.4v.2" />
    </svg>
  )
}

export function LibrariesMock() {
  const toast = useToast()
  const { libraries, jobs } = useMockStore()
  const now = useNow()
  const [layout, setLayout] = useState<Layout>('stacked')
  const [tab, setTab] = useState<LibraryKind>('movies')
  const [open, setOpen] = useState<OpenLibrary | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)

  const movies = useMemo(() => libraries.filter((l) => l.kind === 'movies'), [libraries])
  const shows = useMemo(() => libraries.filter((l) => l.kind === 'shows'), [libraries])
  const openLibrary = open ? libraries.find((l) => l.id === open.id) : undefined
  const show = (id: string, section?: 'edit' | 'remove') => setOpen({ id, section })
  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })

  const table = (kind: LibraryKind) => (
    <LibraryTable
      kind={kind}
      libraries={kind === 'movies' ? movies : shows}
      jobs={jobs}
      now={now}
      onOpen={(id) => show(id)}
      onEdit={(id) => show(id, 'edit')}
      onRemove={(id) => show(id, 'remove')}
    />
  )

  return (
    <div className="libs mock-page">
      <div className="title-row">
        <h1>Libraries</h1>
        <div className="stamp-group">
          <Menu
            label="Actions"
            triggerClassName="btn primary"
            phoneAlign="start"
            items={[
              { label: 'Scan all libraries', onSelect: scanAll },
              mock('Refresh metadata'),
              mock('Clear cache'),
              'separator',
              { label: 'Keyboard shortcuts', onSelect: () => toast(SHORTCUTS) },
            ]}
          >
            Actions
            <ChevronIcon />
          </Menu>
          <button
            type="button"
            className="icon-btn"
            aria-label="Library settings"
            onClick={() => setSettingsOpen(true)}
          >
            <GearIcon />
          </button>
        </div>
      </div>

      <div className="banner mock-banner">
        <NoteIcon />
        <span>{BANNER}</span>
      </div>

      <div className="toolbar mock-toolbar">
        <div className="mock-seg" role="group" aria-label="Layout">
          <button type="button" aria-pressed={layout === 'stacked'} onClick={() => setLayout('stacked')}>
            Stacked
          </button>
          <button type="button" aria-pressed={layout === 'tabs'} onClick={() => setLayout('tabs')}>
            Tabs
          </button>
        </div>
        <span className="count">{libraries.length} libraries</span>
      </div>

      {layout === 'stacked' ? (
        <div className="mock-stack">
          <section className="mock-section" aria-labelledby="mock-movies-h">
            <div className="mock-section-head">
              <h2 id="mock-movies-h">Movies</h2>
              <span className="n">{movies.length} libraries</span>
            </div>
            <Panel className="mock-table-panel">{table('movies')}</Panel>
          </section>
          <section className="mock-section" aria-labelledby="mock-shows-h">
            <div className="mock-section-head">
              <h2 id="mock-shows-h">Shows</h2>
              <span className="n">{shows.length} libraries</span>
            </div>
            <Panel className="mock-table-panel">{table('shows')}</Panel>
          </section>
        </div>
      ) : (
        <>
          <div className="tabs" role="tablist" aria-label="Libraries by kind">
            <button
              id="mock-tab-movies"
              role="tab"
              type="button"
              aria-selected={tab === 'movies'}
              aria-controls="mock-tab-panel"
              onClick={() => setTab('movies')}
            >
              Movies
              <span className="n">{movies.length}</span>
            </button>
            <button
              id="mock-tab-shows"
              role="tab"
              type="button"
              aria-selected={tab === 'shows'}
              aria-controls="mock-tab-panel"
              onClick={() => setTab('shows')}
            >
              Shows
              <span className="n">{shows.length}</span>
            </button>
          </div>
          <div
            id="mock-tab-panel"
            role="tabpanel"
            aria-labelledby={tab === 'movies' ? 'mock-tab-movies' : 'mock-tab-shows'}
          >
            <Panel className="mock-table-panel">{table(tab)}</Panel>
          </div>
        </>
      )}

      {openLibrary && (
        <LibraryDrawer
          library={openLibrary}
          jobs={jobs}
          now={now}
          initialSection={open?.section}
          onClose={() => setOpen(null)}
        />
      )}
      {settingsOpen && <SettingsDrawer onClose={() => setSettingsOpen(false)} />}
    </div>
  )
}
