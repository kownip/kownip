import { usePhoneLayout } from '@kow/shared'
import { DEFAULT_PRIMARY, PHONE_PRIMARY } from '../components/navItems'

const PRIMARY = new Set(DEFAULT_PRIMARY)
const PHONE = new Set(PHONE_PRIMARY)

/** Which destinations get a tab in the tab bar: Dashboard alone at 760px and below, the four defaults above. Fixed for
    now; this is the one place a per-user choice would plug in later, and the side rail, the tab bar and the More screen
    all read it here. */
export function useNavPrimary(): ReadonlySet<string> {
  return usePhoneLayout() ? PHONE : PRIMARY
}
