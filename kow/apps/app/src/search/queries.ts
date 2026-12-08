/** Keys of the catalog search: the quick pane on Home and the results page. `all` marks both old. */
export const searchKeys = {
  all: ['search'] as const,
  quick: (q: string) => ['search', q] as const,
  page: (q: string, kinds: string, libraryId: string) => ['search', 'page', q, kinds, libraryId] as const,
}
