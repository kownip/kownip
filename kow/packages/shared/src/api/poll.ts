/** How often a query reads again, in ms. Every `refetchInterval` in the apps names one of these, so the request rate
    can be read in one place. A hidden tab does not poll. */
export const POLL = {
  /** A screen that follows work as it runs: a job, a probe. */
  live: 2_000,
  /** Something is on the title page's way: a download, a request. */
  watch: 5_000,
  /** A list while work is going on: the download queue, a running download. */
  active: 10_000,
  /** A list that moss moves on by its own pace (it polls the download clients every minute). */
  slow: 30_000,
  /** A list while nothing is going on. */
  idle: 60_000,
} as const

/** `refetchInterval` that reads every `fast` ms while `busy(data)` is true and every `slow` ms otherwise (`false`: not at all). */
export const pollWhile = <T>(busy: (data: T | undefined) => boolean, fast: number = POLL.active, slow: number | false = POLL.idle) =>
  (query: { state: { data: T | undefined } }): number | false => (busy(query.state.data) ? fast : slow)
