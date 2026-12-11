/** The localStorage keys of the shared package, as they have always been written: a saved setting survives only if
    its key string and its shape stay as they are. Each key is defined (`defineKey`) next to the check for its value. */
export const STORAGE_KEYS = {
  look: 'kow-look',
  scheme: 'kow-scheme',
  rail: 'kow.rail',
  recentSearches: 'kow.recentSearches',
  subtitleStyle: 'kow-subtitle-style',
} as const
