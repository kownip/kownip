import './Outline.css'

export interface OutlineItem {
  id: string
  label: string
  /** A short mono tag beside the label, e.g. an HTTP method. */
  badge?: string
}

export interface OutlineGroup {
  id: string
  label: string
  items: OutlineItem[]
}

/** A two-level table of contents for a long page: group titles, then one button per section. The
    page owns the scrolling and which item is current (see `useScrollSpy`); this only draws the list. */
export function Outline({
  groups,
  activeId,
  onSelect,
  label = 'Outline',
}: {
  groups: OutlineGroup[]
  activeId: string | null
  onSelect: (id: string) => void
  label?: string
}) {
  return (
    <nav className="kow-outline" aria-label={label}>
      {groups.map((group) => (
        <div key={group.id} className="kow-outline-group">
          <div className="kow-outline-title">{group.label}</div>
          <ul>
            {group.items.map((item) => (
              <li key={item.id}>
                <button
                  type="button"
                  className="kow-outline-item"
                  aria-current={item.id === activeId ? 'location' : undefined}
                  onClick={() => onSelect(item.id)}
                >
                  {item.badge && <span className="kow-outline-badge">{item.badge}</span>}
                  <span className="kow-outline-label">{item.label}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </nav>
  )
}
