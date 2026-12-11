import { FolderIcon } from '@kow/shared'
import { CLIENT_KINDS, kindInfo, type ClientKind } from '../api/queries/downloadClients'
import { ENGINE_DETAILS } from './downloadEngineDetails'

export type Protocol = 'torrent' | 'usenet'

/** The engine choice: a client kind, or kownip's on-demand engine (the built-in kind of the protocol, `on_demand`). */
export type Engine = ClientKind | 'on_demand'

/** What each engine does, in one line. */
export const ENGINE_ABOUT: Partial<Record<Engine, string>> = {
  usenet_blackhole: 'kownip writes the .nzb file to a folder that another program watches.',
  torrent_blackhole: 'kownip writes the .torrent file to a folder that another program watches.',
}

export const NATIVE_DETAILS = {
  torrent: {
    engineAbout: 'The kownip server downloads the full torrent from peers. When the download finishes, the server imports the media files into your library.',
    davAbout: 'The kownip server adds a stream link to your library after it reads the torrent metadata. When you play or seek, it fetches the required pieces from peers.',
    project: 'librqbit',
    url: 'https://github.com/ikatson/rqbit',
    technology: 'a Rust BitTorrent library that finds peers, downloads pieces, and checks them against the torrent’s hashes.',
    storage: 'The kownip server saves the .torrent metadata and stream links. Playback can leave downloaded pieces on disk for reuse.',
  },
  usenet: {
    engineAbout: 'The kownip server reads the .nzb and downloads the full release from your Usenet provider. When the download finishes, the server imports the media files into your library.',
    davAbout: 'The kownip server reads the .nzb and checks the file layout before adding stream links to your library. Playback fetches the required articles from your Usenet provider.',
    project: 'InfiniDysk',
    url: 'https://github.com/infinidysk/infinidysk',
    technology: 'a set of Rust libraries that read NZBs, map Usenet articles to files, and fetch articles from your provider over NNTP.',
    storage: 'The kownip server saves the .nzb, file layout, and stream links. During playback, it buffers the articles in memory. The media stays with your Usenet provider as Usenet articles.',
  },
}

/** What the engine is: what an engine does, for the Engine heading on the settings step. */
export const ENGINE_WHAT = 'The program that downloads the releases kownip picks.'

export function enginesFor(protocol: Protocol): { native: Engine[]; external: Engine[] } {
  const kinds = CLIENT_KINDS.filter((kind) => kind.protocol === protocol)
  return {
    native: [...kinds.filter((kind) => kind.builtin).map((kind) => kind.value), 'on_demand'],
    external: kinds.filter((kind) => !kind.builtin).map((kind) => kind.value),
  }
}

export function EngineLogo({ engine, size }: { engine: Engine; size: 'sm' | 'md' | 'lg' }) {
  const onDemand = engine === 'on_demand'
  const native = onDemand ? 'dav' : kindInfo(engine).builtin ? 'engine' : undefined
  const logo = onDemand ? undefined : ENGINE_DETAILS[engine]?.logo
  return (
    <span className="acq-logo" data-size={size} data-native={native} aria-hidden="true">
      {native ? <span className="acq-native-mark" /> : logo ? <img src={logo} alt="" /> : <FolderIcon />}
    </span>
  )
}

export function needsOf(kind: ClientKind): string[] {
  const details = ENGINE_DETAILS[kind]
  if (details) return [`Install and run ${kindInfo(kind).label} yourself.`, ...details.needs]
  if (kind === 'usenet') return ["Your provider's host and port", 'Your provider user name and password']
  if (kindInfo(kind).folders) {
    return [
      'Install and run a separate download client that supports a watch folder.',
      'A watch folder the other program reads',
      'The folder it puts finished downloads in',
    ]
  }
  return []
}
