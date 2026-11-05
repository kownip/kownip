import { Fragment, useEffect, useState } from 'react'
import { useSearchParams } from 'react-router'
import { Segmented, Surface, Switch, Tabs, tabPanelId } from '@kow/shared'
import type { Row, Tab } from './plan'

function Control({ row }: { row: Row }) {
  if ('control' in row) return row.control
  // A planned row: drawn at its default, switched off, so it can be seen but not used.
  if (row.kind === 'switch') return <Switch label={row.name} checked={row.value} disabled onChange={() => undefined} />
  return <Segmented label={row.name} options={row.options} value={row.value} disabled onChange={() => undefined} />
}

/** `**bold**` in a description becomes <strong> and `_italic_` becomes <em>; line breaks are kept by the stylesheet. */
const Desc = ({ text }: { text: string }) => (
  <>{text.split(/(\*\*.+?\*\*|_.+?_)/).map((part, i) => {
    if (part.startsWith('**')) return <strong key={i}>{part.slice(2, -2)}</strong>
    if (part.startsWith('_') && part.endsWith('_')) return <em key={i}>{part.slice(1, -1)}</em>
    return part
  })}</>
)

function SettingRow({ row }: { row: Row }) {
  const planned = !('control' in row)
  return (
    <li className="pf-row" data-planned={planned || undefined}>
      <div className="pf-row-text">
        <span className="pf-row-namerow">
          <span className="pf-row-name">{row.name}</span>
          {planned && <span className="pf-soon">Coming soon</span>}
        </span>
        <span className="pf-row-desc"><Desc text={row.desc} /></span>
      </div>
      <div className="pf-row-control"><Control row={row} /></div>
    </li>
  )
}

/** A page of settings in the admin portal's layout: a short note on the left saying what the page is for, the
    settings themselves on the right. */
export function SettingsSection({ tab }: { tab: Tab }) {
  const Wrap = tab.Provider ?? Fragment
  return (
    <Wrap>
    <section className="pf-section" role="tabpanel" id={tabPanelId(tab.id)} aria-labelledby={`tab-${tab.id}`}>
      {tab.lead && <div className="pf-lead">{tab.lead}</div>}
      <div className="pf-intro">
        <h2>{tab.label}</h2>
        <p>{tab.about}</p>
      </div>
      <div className="pf-groups">
        {tab.groups.map((group, i) => (
          <div key={group.title ?? i} className="pf-group">
            {group.title && <h3 className="pf-group-title">{group.title}</h3>}
            <Surface variant="panel" className="pf-panel">
              <ul className="pf-rows">{group.rows.map((row) => <SettingRow key={row.id} row={row} />)}</ul>
            </Surface>
          </div>
        ))}
      </div>
    </section>
    </Wrap>
  )
}

/** How long the old body takes to fade out before the new one is drawn; keep in step with `--dur-fast`. */
const FADE_MS = 150

/** Tabs along the top, one section under them. The open tab is kept in the address (`?tab=subtitles`), so a refresh
    or a shared link lands on it instead of the first tab.
    A tab with `sub` opens a second slider in the same rail, after a divider (`?tab=layout&sub=layout-home`): the main
    tabs choose the area, the sub tabs choose the page type inside it. The rail widens to make room and narrows again
    for a tab with none. */
export function SettingsTabs({ label, tabs }: { label: string; tabs: Tab[] }) {
  const [params, setParams] = useSearchParams()
  const open = tabs.find((t) => t.id === params.get('tab')) ?? tabs[0]!
  // Holding the pointer down and dragging over a slider previews what is under it before anything is chosen: over the main
  // tabs the rail opens for that tab (and shuts over one with no sub tabs), over the sub tabs the page changes to that
  // one. Letting go chooses it; a gesture that is cancelled leaves what was chosen.
  const [over, setOver] = useState<string>()
  const [overSub, setOverSub] = useState<string>()
  const shown = (over ? tabs.find((t) => t.id === over) : undefined) ?? open
  const subs = shown.sub
  // What the slider rests on is what was chosen, not what is previewed: releasing on the previewed tab must still read as a change.
  const rest = subs?.find((t) => t.id === (shown === open ? params.get('sub') : undefined)) ?? subs?.[0]
  const sub = subs?.find((t) => t.id === overSub && shown === open) ?? rest
  // The sub slider stays drawn while the rail narrows, so it can slide shut instead of vanishing.
  const [last, setLast] = useState(subs)
  if (subs && subs !== last) setLast(subs)
  const [settled, setSettled] = useState(false)
  const set = (key: 'tab' | 'sub') => (id: string) => setParams((p) => {
    const next = new URLSearchParams(p)
    next.set(key, id)
    if (key === 'tab') next.delete('sub')
    return next
  }, { replace: true })
  const panel = sub ?? shown
  const [drawn, setDrawn] = useState(panel)
  const calm = typeof window.matchMedia !== 'function' || window.matchMedia('(prefers-reduced-motion: reduce)').matches
  // The body fades out, swaps while it is clear, and fades back in. A newer choice before it has swapped restarts the wait.
  useEffect(() => {
    if (calm || panel.id === drawn.id) return
    const id = window.setTimeout(() => setDrawn(panel), FADE_MS)
    return () => window.clearTimeout(id)
  }, [panel, drawn.id, calm])
  const body = calm ? panel : drawn
  const leaving = body.id !== panel.id
  const section = <div className="pf-fade" data-leaving={leaving || undefined}><SettingsSection key={body.id} tab={body} /></div>
  return (
    <>
      <div className="pf-tabbar">
        <div className="pf-rail" data-material={last ? 'control' : undefined} data-open={subs ? '' : undefined} data-settled={subs && settled ? '' : undefined}>
          <Tabs label={label} tabs={tabs.map((t) => ({ id: t.id, label: t.label }))} value={open.id} onChange={set('tab')} onPreview={setOver} bare={!!last} />
          {last && (
            <div className="pf-rail-sub" inert={!subs} onTransitionEnd={(e) => { if (e.target === e.currentTarget) setSettled(!!subs) }}>
              <div className="pf-rail-sub-in" onTransitionStart={() => setSettled(false)}>
                <span className="pf-rail-div" aria-hidden="true" />
                <Tabs label={`${shown.label} pages`} tabs={last.map((t) => ({ id: t.id, label: t.label }))} value={rest?.id ?? last[0]!.id} onChange={set('sub')} onPreview={setOverSub} bare />
              </div>
            </div>
          )}
        </div>
      </div>
      {open.sub ? (
        <div role="tabpanel" id={tabPanelId(open.id)} aria-labelledby={`tab-${open.id}`}>{section}</div>
      ) : section}
    </>
  )
}
