// The calendar's settings. Each is a followed key: this browser's copy answers at once, and moss keeps it for the user.
import { useStored } from '@kow/shared'
import { CALENDAR_ENABLED, CALENDAR_SPECIALS, CALENDAR_VIEW, CALENDAR_WEEK_START } from '../storageKeys'
import { firstWeekday } from './model'

/** Whether the calendar shows at all. Off hides every way into it and its controls on other pages. */
export const useCalendarEnabled = () => useStored(CALENDAR_ENABLED)
/** The view on a wide screen. */
export const useCalendarView = () => useStored(CALENDAR_VIEW)
export const useWeekStart = () => useStored(CALENDAR_WEEK_START)
export const useCalendarSpecials = () => useStored(CALENDAR_SPECIALS)

/** The first day of the week, 0 for Sunday. */
export const useFirstWeekday = () => firstWeekday(useWeekStart()[0], navigator.language)
