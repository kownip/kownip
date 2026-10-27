import { ChevronIcon } from '../components/icons'
import { Menu } from '../components/Menu'
import { mockMessage, useToast } from '../hooks/useToast'
import './pages.css'

const SHORTCUTS = 'Press / to search. Press Escape to close a menu or leave the search field.'

export function Libraries() {
  const toast = useToast()
  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })
  return (
    <div className="title-row">
      <h1>Libraries</h1>
      <div className="stamp-group">
        <Menu
          label="Actions"
          triggerClassName="btn primary"
          phoneAlign="start"
          items={[
            mock('Scan all libraries'),
            mock('Refresh metadata'),
            mock('Clear cache'),
            'separator',
            { label: 'Keyboard shortcuts', onSelect: () => toast(SHORTCUTS) },
          ]}
        >
          Actions
          <ChevronIcon />
        </Menu>
      </div>
    </div>
  )
}
