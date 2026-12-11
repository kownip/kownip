import { Select } from '@kow/shared'
import { SWIPE_ACTIONS, SWIPE_ACTION_NAMES, saveSwipe, useSwipes, type SwipeSlot } from '../title/swipeActions'

/** One swipe setting: what a short or long swipe one way across an episode does. Kept in this browser. */
export function SwipeSetting({ slot, name }: { slot: SwipeSlot; name: string }) {
  const swipes = useSwipes()
  const value = swipes[slot]
  return (
    <Select name={name} value={SWIPE_ACTION_NAMES[value]} hideName
      items={SWIPE_ACTIONS.map((action) => ({ label: SWIPE_ACTION_NAMES[action], checked: action === value, onSelect: () => saveSwipe(slot, action) }))} />
  )
}
