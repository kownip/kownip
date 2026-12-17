// The Watch Together page's way out on a wide window: back to Home. (Closing the room's player comes back to this page, so the
// browser's history does not lead out of it.)
import { useNavigate } from 'react-router'
import { BackIcon } from '@kow/shared'

export function BackHome() {
  const navigate = useNavigate()
  return (
    <button type="button" className="icon-btn dk-back" data-material="control" aria-label="Back to Home" title="Back to Home" onClick={() => void navigate('/')}>
      <BackIcon />
    </button>
  )
}
