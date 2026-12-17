/** moss opens this many connections when the field is empty. */
export const DEFAULT_CONNECTIONS = 8
/** The server's cap on kept-open connections. */
const MAX_CONNECTIONS = 8

/** The most connections the server keeps open with `connections` in all. */
const maxIdle = (connections: number) => Math.min(connections, MAX_CONNECTIONS)
/** What the server uses when the field is empty: 2, or fewer to fit. */
export const fittedIdle = (connections: number) => Math.min(2, maxIdle(connections))

/** Why the server would refuse the kept-open connections, in words; the form checks it itself (the input has no
    `max`), so the refusal opens the section. */
export function idleError(idle: string, connections: number): string | undefined {
  if (!idle) return undefined
  const n = Number(idle)
  if (n >= 0 && n <= maxIdle(connections)) return undefined
  return n > connections ? `Use no more than the ${connections} connections.` : `Use 0 to ${maxIdle(connections)}.`
}
