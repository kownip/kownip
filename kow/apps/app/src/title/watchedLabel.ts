/** The name of the watched button: it says what a tap does, so it is "Set Unwatched" on a watched item. */
export const setWatchedLabel = (watched: boolean) => (watched ? 'Set Unwatched' : 'Set Watched')

/** The same for a whole show. The accessible name starts with the visible label. */
export const setShowWatchedLabel = (watched: boolean) => `${setWatchedLabel(watched)}: whole show`
