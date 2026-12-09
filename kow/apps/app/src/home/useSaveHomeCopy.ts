import { useEffect } from 'react'
import { useQueryClient, type QueryClient, type QueryKey } from '@tanstack/react-query'
import { librariesQuery } from '@kow/shared'
import { MAX_ROW, type Title } from './model'
import { saveHomeCopy, type HomeCopy, type SavedHero } from './homeCopy'
import { CONTINUE_CARD_KEY, DEFERRED_ROW_KEY, HOME_ROWS, continueCardKey, deferredRowKey, shelvesOf } from './useHomeRows'
import { heroReadyKey, savedHero, type ReadyHero } from './heroReady'
import { homeCollectionsQuery } from '../queries/rows'
import { continueKeys } from '../queries/titles'
import type { ContinueItem } from '../queries/titleCalls'

/** How long the Home queries are quiet before the copy is written, so a whole load is one write. */
const SETTLE_MS = 300

const WATCHED = new Set<unknown>(['row', DEFERRED_ROW_KEY[0], homeCollectionsQuery().queryKey[0], librariesQuery().queryKey[0], CONTINUE_CARD_KEY, 'home-hero-ready'])
/** The queries whose answers make the copy. Series pages have a Continue watching query of their own (a longer key). */
const watched = (key: QueryKey) => WATCHED.has(key[0]) || (key[0] === continueKeys.all[0] && key.length === 1)

/** What Home has now, from answers that came from moss this visit, or nothing while a query is loading or a fixed
    shelf, the libraries or the collections have not answered: a visit that failed keeps the copy it found. */
function collect(client: QueryClient, scope: string): Omit<HomeCopy, 'v' | 'at'> | undefined {
  if (client.isFetching({ predicate: (query) => watched(query.queryKey) })) return undefined
  const fresh = <T>(key: QueryKey): T | undefined => {
    const state = client.getQueryState<T>(key)
    return state?.status === 'success' && state.dataUpdatedAt > 0 ? state.data : undefined
  }
  const fixed = HOME_ROWS.map((row) => [row.id, fresh<Title[]>(['row', row.id])] as const)
  const libraries = fresh<{ items: { id: string; name: string }[] }>(librariesQuery().queryKey)
  const collections = fresh<{ items: { id: string; name: string }[] }>(homeCollectionsQuery().queryKey)
  const list = fresh<{ items: ContinueItem[] }>(continueKeys.all)
  if (!libraries || !collections || !list || fixed.some(([, items]) => !items)) return undefined
  const cards = list.items.flatMap((entry) => fresh<Title>(continueCardKey(entry)) ?? [])
  const firstRow = fixed.find(([, items]) => items!.length)?.[1] ?? []
  const heroes = Object.fromEntries([...cards, ...firstRow.slice(0, MAX_ROW)].flatMap((t): [string, SavedHero][] => {
    const hero = fresh<ReadyHero>(heroReadyKey(t.kind, t.id))
    return hero ? [[`${t.kind}:${t.id}`, savedHero(hero)]] : []
  }))
  const shelves = shelvesOf(collections.items, libraries.items)
  return {
    fixed: Object.fromEntries(fixed.map(([id, items]) => [id, items!.slice(0, MAX_ROW)])),
    shelves,
    continue: cards,
    heroes,
    deferred: Object.fromEntries(shelves.flatMap((shelf) => {
      const items = fresh<Title[]>(deferredRowKey(scope, shelf))
      return items?.length ? [[`${shelf.kind}:${shelf.id}`, items.slice(0, MAX_ROW)]] : []
    })),
  }
}

/** Saves the copy of Home once its queries have settled, and again when they settle after a change. */
export function useSaveHomeCopy(scope: string) {
  const client = useQueryClient()
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined
    const settle = () => {
      clearTimeout(timer)
      timer = setTimeout(() => {
        const now = collect(client, scope)
        if (now) saveHomeCopy(scope, now)
      }, SETTLE_MS)
    }
    settle()
    const stop = client.getQueryCache().subscribe((event) => {
      if (event.type === 'updated' && (event.action.type === 'success' || event.action.type === 'error') && watched(event.query.queryKey)) settle()
    })
    return () => { stop(); clearTimeout(timer) }
  }, [client, scope])
}
