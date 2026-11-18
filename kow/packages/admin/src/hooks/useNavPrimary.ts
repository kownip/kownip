import { DEFAULT_PRIMARY } from '../components/navItems'

const PRIMARY = new Set(DEFAULT_PRIMARY)

/** Which destinations get a tab in the phone bar. Fixed for now; this is the one place a per-user
    choice would plug in later, and the side rail, the tab bar and the More screen all read it here. */
export function useNavPrimary(): ReadonlySet<string> {
  return PRIMARY
}
