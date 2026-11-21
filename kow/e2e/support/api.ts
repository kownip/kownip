// moss API calls for setup: sign in as the admin, create users, find the movie. Plain HTTP, no browser.
import { request, type APIRequestContext } from '@playwright/test'
import { ADMIN, MOVIE_TITLE, servers } from './env'

export interface TestUser {
  id: string
  username: string
  password: string
}

interface Hit { kind: string; id: string; title?: string; name?: string }
export interface Movie { id: string; title: string; libraryId: string; durationS: number }

let counter = 0
const run = Date.now().toString(36)

export class Admin {
  private constructor(private readonly api: APIRequestContext, private movieCache?: Movie) {}

  static async signIn(): Promise<Admin> {
    const api = await request.newContext({ baseURL: servers().mossUrl })
    const res = await api.post('/api/v1/auth/login', { data: ADMIN })
    if (!res.ok()) throw new Error(`admin sign-in failed: ${res.status()}`)
    return new Admin(api)
  }

  async dispose() { await this.api.dispose() }

  /** The movie, looked up by title through the search API. Its library and length come from the movie record. */
  async movie(): Promise<Movie> {
    if (this.movieCache) return this.movieCache
    const res = await this.api.get('/api/v1/search', { params: { q: MOVIE_TITLE } })
    if (!res.ok()) throw new Error(`search failed: ${res.status()}`)
    const body = (await res.json()) as { items: Hit[] }
    const hit = body.items.find((h) => h.kind === 'movie' && (h.title ?? h.name) === MOVIE_TITLE)
    if (!hit) throw new Error(`The library has no movie titled "${MOVIE_TITLE}". Set E2E_MOVIE to a movie that exists.`)
    const detail = (await (await this.api.get(`/api/v1/movies/${hit.id}`)).json()) as Record<string, unknown>
    const libraryId = String(detail.library_id)
    const durationS = Number(detail.duration_s ?? (Number(detail.duration_ms ?? 0) / 1000))
    this.movieCache = { id: hit.id, title: MOVIE_TITLE, libraryId, durationS }
    return this.movieCache
  }

  /** New users with a fresh name each, allowed to see the movie's library. */
  async createUsers(count: number, tag: string): Promise<TestUser[]> {
    const movie = await this.movie()
    const users: TestUser[] = []
    for (let i = 0; i < count; i++) {
      const username = `${tag}${run}${++counter}`.replace(/[^a-z0-9]/gi, '').toLowerCase()
      const password = `${username}pass1234`
      const res = await this.api.post('/api/v1/admin/users', { data: { username, password } })
      if (!res.ok()) throw new Error(`create user failed: ${res.status()} ${await res.text()}`)
      users.push({ id: ((await res.json()) as { id: string }).id, username, password })
    }
    const url = `/api/v1/admin/libraries/${movie.libraryId}/access`
    const access = (await (await this.api.get(url)).json()) as { role_ids: string[]; user_ids: string[] }
    const put = await this.api.put(url, { data: { ...access, user_ids: [...access.user_ids, ...users.map((u) => u.id)] } })
    if (!put.ok()) throw new Error(`library access failed: ${put.status()} ${await put.text()}`)
    return users
  }
}
