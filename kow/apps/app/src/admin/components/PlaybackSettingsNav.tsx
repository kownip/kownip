import type { ComponentType } from 'react'
import { FileVideoIcon, PlayIcon, type IconProps } from '@kow/shared'
import { AREAS, PLAYBACK_AREAS } from '../pages/settingsModel'
import { PLAYBACK_PATH, PLAYBACK_SETTINGS } from './navItems'
import { SettingsNav } from './SettingsNav'

/** The side rail icon of each Playback settings tab. */
const ICONS: Record<string, ComponentType<IconProps>> = { playback: PlayIcon, transcoding: FileVideoIcon }

/** The tabs of the Playback settings view, listed under Playback in the side rail while you are on Playback. */
export function PlaybackSettingsNav() {
  const tabs = AREAS.filter((area) => PLAYBACK_AREAS.includes(area.id)).map((a) => ({ id: a.id, label: a.title, icon: ICONS[a.id] }))
  return <SettingsNav page={PLAYBACK_PATH} settings={PLAYBACK_SETTINGS} tabs={tabs} />
}
