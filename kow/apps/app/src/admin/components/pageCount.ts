/** How many pages `total` rows fill: 1 for an empty list. */
export const pagesFor = (total: number, size: number) => Math.max(1, Math.ceil(total / size))
