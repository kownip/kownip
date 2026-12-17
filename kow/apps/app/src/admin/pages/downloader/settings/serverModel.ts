/* The form of a built-in Usenet server (a download client of kind `usenet`) and of the built-in torrent client: the
   values as a form holds them, what it sends, and what it refuses before it sends. No React here. */
import type { DownloadClient, DownloadClientInput } from '../../../api/queries/downloadClients'
import { DEFAULT_CONNECTIONS, idleError } from '../../../components/ClientFastStart'

type OnImportFailure = NonNullable<DownloadClientInput['on_import_failure']>

export interface ServerForm {
  name: string
  host: string
  port: string
  tls: boolean
  username: string
  /** Empty on an edit keeps the stored password. */
  secret: string
  connections: string
  /** Empty: the server fits its default (2) to the connections. */
  idle: string
  onDemand: boolean
  enabled: boolean
  category: string
  priority: string
  tags: string[]
  removeCompleted: boolean
  removeFailed: boolean
  onImportFailure: OnImportFailure
  redownloadFailed: boolean
}

/** The port of the Usenet providers over TLS; a new server starts there. */
export const USENET_TLS_PORT = '563'

const numberText = (n: number | null | undefined) => (n != null ? String(n) : '')

export const serverFormOf = (client?: DownloadClient, onDemand = false): ServerForm => ({
  name: client?.name ?? '',
  host: client?.host ?? '',
  port: client ? numberText(client.port || null) : USENET_TLS_PORT,
  tls: client?.use_tls ?? true,
  username: client?.username ?? '',
  secret: '',
  connections: numberText(client?.connections),
  idle: numberText(client?.idle_connections),
  onDemand: client?.on_demand ?? onDemand,
  enabled: client?.enabled ?? true,
  category: client?.category ?? 'kownip',
  priority: String(client?.priority ?? 1),
  tags: client?.tags ?? [],
  removeCompleted: client?.remove_completed ?? true,
  removeFailed: client?.remove_failed ?? true,
  onImportFailure: client?.on_import_failure ?? 'wait',
  redownloadFailed: client?.redownload_failed ?? true,
})

/** What a new server is called when its name is left empty. */
export const DEFAULT_SERVER_NAME = 'Usenet server'

export function serverInput(form: ServerForm, client?: DownloadClient): DownloadClientInput {
  return {
    name: form.name.trim() || DEFAULT_SERVER_NAME,
    kind: 'usenet',
    host: form.host.trim(),
    ...(form.port ? { port: Number(form.port) } : {}),
    use_tls: form.tls,
    username: form.username.trim(),
    // An empty password on an edit keeps the stored one.
    ...(form.secret || !client ? { secret: form.secret } : {}),
    category: form.category.trim() || 'kownip',
    priority: Number(form.priority) || 1,
    enabled: form.enabled,
    remove_completed: form.removeCompleted,
    remove_failed: form.removeFailed,
    on_import_failure: form.onImportFailure,
    redownload_failed: form.redownloadFailed,
    on_demand: form.onDemand,
    tags: form.tags,
    // Left out, kownip opens 8.
    ...(form.connections ? { connections: Number(form.connections) } : {}),
    ...(form.idle ? { idle_connections: Number(form.idle) } : {}),
  }
}

/** The connection counts the server would refuse, by field: the form checks them itself (the inputs have no `max`). */
export function serverProblems(form: ServerForm): Partial<Record<keyof ServerForm, string>> {
  const problems: Partial<Record<keyof ServerForm, string>> = {}
  const connections = Number(form.connections) || DEFAULT_CONNECTIONS
  const idle = idleError(form.idle, connections)
  if (idle) problems.idle = idle
  return problems
}

/** A save that takes the source from library files: a server that signs in somewhere else is another provider. kownip
    decides, this only says when to ask it first. */
export const takesSource = (form: ServerForm, client?: DownloadClient) =>
  !!client && (form.host.trim() !== client.host || Number(form.port) !== client.port || form.username.trim() !== client.username)

/** The fields of a server form, by the name the API gives them, so a refusal lands on the field it is about. */
export const SERVER_FIELD: Record<string, keyof ServerForm> = {
  name: 'name', host: 'host', port: 'port', username: 'username', secret: 'secret', connections: 'connections', idle_connections: 'idle',
  category: 'category', priority: 'priority', tags: 'tags', on_import_failure: 'onImportFailure', redownload_failed: 'redownloadFailed',
}

// --- the torrent client -----------------------------------------------------------

export interface TorrentForm { seedRatio: string; seedMinutes: string; onDemand: boolean }

/** What a new built-in torrent client is called. */
export const DEFAULT_TORRENT_NAME = 'Torrent Engine'

export const torrentFormOf = (client?: DownloadClient, onDemand = false): TorrentForm => ({
  seedRatio: numberText(client?.seed_ratio),
  seedMinutes: numberText(client?.seed_minutes),
  onDemand: client?.on_demand ?? onDemand,
})

export function torrentProblems(form: TorrentForm): Partial<Record<keyof TorrentForm, string>> {
  const problems: Partial<Record<keyof TorrentForm, string>> = {}
  if (form.seedRatio && !(Number(form.seedRatio) >= 0 && Number(form.seedRatio) <= 1000)) problems.seedRatio = 'Use 0 to 1000, or leave it empty.'
  if (form.seedMinutes && !(Number.isInteger(Number(form.seedMinutes)) && Number(form.seedMinutes) >= 0)) problems.seedMinutes = 'Use a whole number of minutes, or leave it empty.'
  return problems
}

/** The whole client of the torrent form. What the form does not show goes back as the client has it. */
export function torrentInput(form: TorrentForm, client?: DownloadClient): DownloadClientInput {
  return {
    ...(client ? serverLikeInput(client) : { name: DEFAULT_TORRENT_NAME, kind: 'torrent' as const }),
    on_demand: form.onDemand,
    ...(!form.onDemand && form.seedRatio ? { seed_ratio: Number(form.seedRatio) } : {}),
    ...(!form.onDemand && form.seedMinutes ? { seed_minutes: Number(form.seedMinutes) } : {}),
  }
}

export const TORRENT_FIELD: Record<string, keyof TorrentForm> = { seed_ratio: 'seedRatio', seed_minutes: 'seedMinutes' }

/** A saved client as the input that saves it again unchanged (the password stays). */
export function serverLikeInput(client: DownloadClient): DownloadClientInput {
  return {
    name: client.name,
    kind: client.kind,
    host: client.host,
    ...(client.port ? { port: client.port } : {}),
    use_tls: client.use_tls,
    username: client.username,
    category: client.category,
    priority: client.priority,
    enabled: client.enabled,
    remove_completed: client.remove_completed,
    remove_failed: client.remove_failed,
    on_import_failure: client.on_import_failure,
    redownload_failed: client.redownload_failed,
    on_demand: client.on_demand,
    tags: client.tags,
    ...(client.connections != null ? { connections: client.connections } : {}),
    ...(client.idle_connections != null ? { idle_connections: client.idle_connections } : {}),
  }
}

/** The number of connections a server opens, as the form says (empty: 8). */
export const connectionsOf = (client: Pick<DownloadClient, 'connections'>) => client.connections ?? DEFAULT_CONNECTIONS
