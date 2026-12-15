import type { ComponentType } from 'react'
import { LinkIcon, MetadataIcon, NameTagIcon, SettingsIcon, SkipForwardIcon, type IconProps } from '@kow/shared'
import { AREAS, LIBRARY_AREAS } from '../pages/settingsModel'
import { LIBRARY_PATH, LIBRARY_SETTINGS } from './navItems'
import { SettingsNav } from './SettingsNav'

/** The side rail icon of each Library settings tab. */
const ICONS: Record<string, ComponentType<IconProps>> = {
  defaults: SettingsIcon, metadata: MetadataIcon, segments: SkipForwardIcon, naming: NameTagIcon, sharing: LinkIcon,
}

/** The tabs of the Library settings view, listed under Library in the side rail while you are on Library. */
export function LibrarySettingsNav() {
  const tabs = AREAS.filter((area) => LIBRARY_AREAS.includes(area.id)).map((a) => ({ id: a.id, label: a.title, icon: ICONS[a.id] }))
  return <SettingsNav page={LIBRARY_PATH} settings={LIBRARY_SETTINGS} tabs={tabs} />
}
