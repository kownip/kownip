import { Select, useAcquisition } from '@kow/shared'
import { SWIPE_ACTIONS, SWIPE_ACTION_NAMES, saveSwipe, useSwipes, type SwipeSlot } from '../title/swipeActions'

/** One swipe setting: what a short or long swipe one way across an episode does. Kept in this browser.
    Without acquisition there is no Search, so a swipe set to it does nothing. */
export function SwipeSetting({ slot, name }: { slot: SwipeSlot; name: string }) {
  const swipes = useSwipes()
  const acquisition = useAcquisition()
  const actions = SWIPE_ACTIONS.filter((action) => acquisition || action !== 'search')
  const value = actions.includes(swipes[slot]) ? swipes[slot] : 'none'
  return (
    <Select name={name} value={SWIPE_ACTION_NAMES[value]} hideName
      items={actions.map((action) => ({ label: SWIPE_ACTION_NAMES[action], checked: action === value, onSelect: () => saveSwipe(slot, action) }))} />
  )
}
