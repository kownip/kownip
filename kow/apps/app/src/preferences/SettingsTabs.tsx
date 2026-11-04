import { Fragment } from 'react'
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

/** Tabs along the top, one section under them. The open tab is kept in the address (`?tab=subtitles`), so a refresh
    or a shared link lands on it instead of the first tab. */
export function SettingsTabs({ label, tabs }: { label: string; tabs: Tab[] }) {
  const [params, setParams] = useSearchParams()
  const open = tabs.find((t) => t.id === params.get('tab')) ?? tabs[0]!
  const setId = (id: string) => setParams((p) => { const next = new URLSearchParams(p); next.set('tab', id); return next }, { replace: true })
  return (
    <>
      <div className="pf-tabbar">
        <Tabs label={label} tabs={tabs.map((t) => ({ id: t.id, label: t.label }))} value={open.id} onChange={setId} />
      </div>
      <SettingsSection key={open.id} tab={open} />
    </>
  )
}
