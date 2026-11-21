// The lounge transport: the viewer's commands go to the room, the driver does the automatic work.
import type { Transport, TransportFactory } from '../player/transport'
import type { Driver } from './driver'

export function createLoungeTransport(driver: Driver): TransportFactory {
  return (video) => {
    driver.attach(video)
    const t: Transport = {
      play: (origin) => (origin === 'user' ? driver.userPlay() : Promise.resolve()),
      pause: (origin) => { if (origin === 'user') driver.userPause() },
      seek: (seconds, origin) => { if (origin === 'user') driver.userSeek(seconds) },
      skip: (by, origin) => {
        const el = video()
        if (origin !== 'user') return el?.currentTime ?? 0
        return driver.userSkip(by)
      },
    }
    return t
  }
}
