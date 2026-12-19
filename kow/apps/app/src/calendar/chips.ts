/** The most releases a day of the month shows before the rest go behind "+n more". */
const MOST_CHIPS = 3

/** How many of a day's `total` releases show in a box `height` high. When some stay behind, "+n more" needs its own line.
    Without a measure (`room` undefined) the most. At least one shows. */
export function chipsShown(total: number, room: { height: number; chip: number; more: number } | undefined): number {
  const fit = (height: number) => (room ? Math.min(MOST_CHIPS, Math.max(1, Math.floor(height / room.chip))) : MOST_CHIPS)
  return total <= fit(room?.height ?? 0) ? total : fit((room?.height ?? 0) - (room?.more ?? 0))
}
