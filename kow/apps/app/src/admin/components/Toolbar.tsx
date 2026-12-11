import type { ReactNode } from 'react'
import './Toolbar.css'
import './ListPage.css'

/**
 * The page toolbar every list page shares: a lead at the left (the count and a note) and icon-only
 * tools at the right end. Build the tools from `ToolGroup`s separated by `ToolDivider`s, every
 * button an `icon-btn` with its `Tip` inside. Put `page-head` on the page root to get the phone
 * layout where the tools share the title's row. See the page recipe in AGENTS.md.
 */
export function Toolbar({ label, lead, children }: { label: string; lead?: ReactNode; children: ReactNode }) {
  return (
    <div className="toolbar" role="toolbar" aria-label={label}>
      <div className="toolbar-lead">{lead}</div>
      <div className="toolbar-tools">{children}</div>
    </div>
  )
}

/** Icons that belong together. `bulk` is for actions on a selection: a flat hover fill. `float` marks
    the group that floats above the bottom nav on a phone (the selection's actions). */
export function ToolGroup({ bulk = false, float = false, children }: { bulk?: boolean; float?: boolean; children: ReactNode }) {
  return <div className={`tool-group${bulk ? ' bulk' : ''}${float ? ' float' : ''}`}>{children}</div>
}

/** A hairline between two groups that both have something in them; never leave one on its own. */
export function ToolDivider() {
  return <span className="tool-divider" aria-hidden="true" />
}

/** The side rail's quiet tooltip, placed below the icon: visible on hover and keyboard focus only. */
export function Tip({ children, end = false }: { children: ReactNode; end?: boolean }) {
  return (
    <span className={`tip${end ? ' tip-end' : ''}`} aria-hidden="true" data-material="tip">
      {children}
    </span>
  )
}
