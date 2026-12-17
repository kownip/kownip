/* The form of one Usenet account of a downloader: the values as a form holds them, the account it sends, the list of
   accounts a save sends (the API takes the whole list), and what it refuses before it sends. No React here. */
import { accountInputs, type DownloadClientAccount, type DownloadClientAccountInput, type Downloader } from '../../../api/queries/downloader'
import type { Problems } from './settingsModel'

export interface AccountForm {
  name: string
  host: string
  port: string
  tls: boolean
  username: string
  /** Empty on an edit keeps the stored password. */
  password: string
  connections: string
  priority: string
  enabled: boolean
}

/** The port of the Usenet providers over TLS; a new account starts there. */
export const USENET_TLS_PORT = '563'
/** kownip opens this many connections when the field is empty. */
export const DEFAULT_CONNECTIONS = 8

export const accountFormOf = (account?: DownloadClientAccount, priority = 0): AccountForm => ({
  name: account?.name ?? '',
  host: account?.host ?? '',
  port: account ? String(account.port) : USENET_TLS_PORT,
  tls: account?.use_tls ?? true,
  username: account?.username ?? '',
  password: '',
  connections: account ? String(account.connections) : '',
  priority: String(account?.priority ?? priority),
  enabled: account?.enabled ?? true,
})

const wholeIn = (text: string, min: number, max: number) => {
  const n = Number(text)
  return Number.isInteger(n) && n >= min && n <= max
}

export function accountProblems(form: AccountForm): Problems<AccountForm> {
  const problems: Problems<AccountForm> = {}
  if (!form.host.trim()) problems.host = "Type the host of your provider's news server."
  if (!wholeIn(form.port, 1, 65535)) problems.port = 'Use a port from 1 to 65535.'
  if (form.connections && !wholeIn(form.connections, 1, 200)) problems.connections = 'Use 1 to 200 connections.'
  if (!wholeIn(form.priority, 0, 99)) problems.priority = 'Use a whole number from 0 to 99.'
  return problems
}

/** The account a form sends. An edit keeps the account's id, its kept-open count, and its password unless one is typed. */
export function accountInput(form: AccountForm, account?: DownloadClientAccount): DownloadClientAccountInput {
  return {
    ...(account ? { id: account.id } : {}),
    name: form.name.trim() || form.host.trim(),
    host: form.host.trim(),
    port: Number(form.port),
    use_tls: form.tls,
    username: form.username.trim(),
    ...(form.password || !account ? { password: form.password } : {}),
    connections: Number(form.connections) || DEFAULT_CONNECTIONS,
    priority: Number(form.priority),
    enabled: form.enabled,
    ...(account?.idle_connections != null ? { idle_connections: account.idle_connections } : {}),
  }
}

/** The whole list of accounts with `input` in place of the account of its id, or added at the end when it is new. */
export function withAccount(client: Downloader, input: DownloadClientAccountInput): DownloadClientAccountInput[] {
  const rest = accountInputs(client)
  if (!input.id) return [...rest, input]
  return rest.map((a) => (a.id === input.id ? input : a))
}

export const withoutAccount = (client: Downloader, id: string): DownloadClientAccountInput[] => accountInputs(client).filter((a) => a.id !== id)

/** The priority a new account starts with: a fallback after the last one, or the primary when there is none. */
export const nextPriority = (accounts: readonly Pick<DownloadClientAccount, 'priority'>[]) =>
  accounts.length === 0 ? 0 : Math.min(99, Math.max(...accounts.map((a) => a.priority)) + 1)

/** The fields of an account form by the name the API gives them (`accounts.0.use_tls` is `use_tls`). */
export const ACCOUNT_FIELDS: Record<string, keyof AccountForm> = { use_tls: 'tls' }
