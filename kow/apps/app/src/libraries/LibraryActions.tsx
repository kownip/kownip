import { DotsIcon, InfoIcon, LibraryIcon, Menu, PinIcon, type MenuEntry } from '@kow/shared'
import { useNavigate } from 'react-router'
import type { Library } from './model'

/** A library's pin button and its ⋯ menu: what everyone can do. `onInfo` opens the Get info drawer. */
export function LibraryActions({ lib, pinned, onPin, onInfo }: { lib: Library; pinned: boolean; onPin: () => void; onInfo: () => void }) {
  const navigate = useNavigate()
  const items: MenuEntry[] = [
    { label: 'Open library', icon: <LibraryIcon />, onSelect: () => navigate(`/library/${lib.id}`) },
    { label: 'Get info…', icon: <InfoIcon />, onSelect: onInfo },
    'separator',
    { label: pinned ? 'Unpin from Browse' : 'Pin to Browse', icon: <PinIcon />, onSelect: onPin },
  ]
  return (
    <span className="lb-actions">
      <button type="button" className="icon-btn" aria-pressed={pinned} aria-label={`${pinned ? 'Unpin' : 'Pin'} ${lib.name}`} title={pinned ? 'Unpin from Browse' : 'Pin to Browse'} onClick={onPin}><PinIcon /></button>
      <Menu label={`${lib.name} actions`} triggerLabel={`${lib.name} actions`} triggerClassName="icon-btn" alignStart={false} items={items}><DotsIcon /></Menu>
    </span>
  )
}
