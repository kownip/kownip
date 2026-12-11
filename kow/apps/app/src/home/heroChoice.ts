import type { Title } from './model'

/** The title Home features when there is nothing to resume: the first with a poster, else the first. `chosenId` is the one
    it features now. While it stays in the row it is kept, so that posters that arrive do not make the hero hop; one with
    no poster gives way to the first that has one. */
export function chooseFeatured(row: readonly Title[], chosenId?: string): Title | undefined {
  const now = row.find((t) => t.id === chosenId)
  return now?.poster ? now : row.find((t) => t.poster) ?? now ?? row[0]
}
