import { ApiError, requestWithStatus, type MossRequestInit } from './request'
import type { paths } from './schema'

/* The calls to moss. The types come from the spec (`schema.d.ts`): the path and its method must exist, the parameters
   and the body are checked, and the answer has the type of the spec's JSON answers. `request.ts` sends the request. */

type Method = 'get' | 'post' | 'put' | 'patch' | 'delete'
type Json<T> = { content: { 'application/json': T } }

/** The paths that have the method. */
export type ApiPath<M extends Method> = { [P in keyof paths]: paths[P] extends Record<M, object> ? P : never }[keyof paths]

type Operation<M extends Method, P extends ApiPath<M>> = P extends unknown ? paths[P][M] : never

type Params<O> = O extends { parameters: infer A extends { path?: unknown; query?: unknown } } ? Pick<A, 'path' | 'query'> : never

type Body<O> = O extends { requestBody?: never } ? { body?: never }
  : O extends { requestBody: Json<infer B> } ? { body: B }
  : O extends { requestBody?: Json<infer B> } ? { body?: B }
  : never

/** What a call takes: the path and query parameters, the body, and how to send it. */
type Options<O> = O extends unknown ? Params<O> & Body<O> & Omit<MossRequestInit, 'method' | 'body'> : never

/** The options can be left out when none is required. */
type Optional<T> = Record<never, never> extends T ? [options?: T] : [options: T]

/** Each 2xx answer with its status. An answer without a body is `undefined`. */
type Answers<O> = O extends { responses: infer R }
  ? { [S in keyof R & (200 | 201 | 202 | 204 | 207)]: { status: S; data: R[S] extends Json<infer T> ? T : R[S] extends { content?: never } ? undefined : never } }[keyof R & (200 | 201 | 202 | 204 | 207)]
  : never

/** The answer of a call, for example `ApiAnswer<'get', '/api/v1/jobs'>`. */
export type ApiAnswer<M extends Method, P extends ApiPath<M>> = Answers<Operation<M, P>>['data']

/** The query parameters of a call. */
export type ApiQuery<M extends Method, P extends ApiPath<M>> = Exclude<Options<Operation<M, P>>['query'], undefined>

/** The body of a call. */
export type ApiBody<M extends Method, P extends ApiPath<M>> = Exclude<Options<Operation<M, P>>['body'], undefined>

type Values = Record<string, unknown>

function fill(path: string, { path: names = {}, query = {} }: { path?: Values; query?: Values } = {}): string {
  const filled = path.replace(/\{(\w+)\}/g, (_, name: string) => encodeURIComponent(String(names[name])))
  const params = new URLSearchParams()
  for (const [name, value] of Object.entries(query)) {
    for (const item of Array.isArray(value) ? value : [value]) if (item !== undefined) params.append(name, String(item))
  }
  const text = params.toString()
  return text ? `${filled}?${text}` : filled
}

/** The address of a GET without the API base, for what `api` cannot read: a stream, a text file, a socket. */
export const apiUrl = <P extends ApiPath<'get'>>(path: P, ...[params]: Optional<Params<Operation<'get', P>>>): string => fill(path, params)

/** One call with its HTTP status, for an endpoint where the statuses mean different things. */
export function apiWithStatus<M extends Method, P extends ApiPath<M>>(method: M, path: P, ...[options]: Optional<Options<Operation<M, P>>>) {
  const { path: names, query, ...init }: { path?: Values; query?: Values } & MossRequestInit = options ?? {}
  return requestWithStatus(fill(path, { path: names, query }), { ...init, method: method.toUpperCase() as Uppercase<M> }) as Promise<Answers<Operation<M, P>>>
}

const call = <M extends Method>(method: M) =>
  async <P extends ApiPath<M>>(path: P, ...options: Optional<Options<Operation<M, P>>>): Promise<ApiAnswer<M, P>> =>
    (await apiWithStatus(method, path, ...options)).data

/** `api.get('/api/v1/movies/{id}', { path: { id } })`. Array values repeat their query parameter, and an undefined value
    is left out. */
export const api = { get: call('get'), post: call('post'), put: call('put'), patch: call('patch'), delete: call('delete') }

/** For `.catch`: gives `value` when moss answers 404, and throws any other error again. */
export const on404 = <T>(value: T) => (err: unknown): T => {
  if (err instanceof ApiError && err.status === 404) return value
  throw err
}

/** A request body in which the fields `K` can be left out. moss gives them a default, but the generator types a field with
    a `default` as required. */
export type Defaulted<T, K extends keyof T> = Omit<T, K> & Partial<Pick<T, K>>
