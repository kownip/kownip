import { createContext, useContext, useMemo, useState, type ReactNode } from 'react'

interface GlobalSearch {
  query: string
  setQuery: (value: string) => void
}

const SearchContext = createContext<GlobalSearch | null>(null)

/** Holds the header search value so a screen can filter by it later. The shell filters nothing. */
export function GlobalSearchProvider({ children }: { children: ReactNode }) {
  const [query, setQuery] = useState('')
  const value = useMemo(() => ({ query, setQuery }), [query])
  return <SearchContext.Provider value={value}>{children}</SearchContext.Provider>
}

export function useGlobalSearch(): GlobalSearch {
  const ctx = useContext(SearchContext)
  if (!ctx) throw new Error('useGlobalSearch needs a GlobalSearchProvider')
  return ctx
}
