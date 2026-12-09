// Keep a small number of shelf requests in flight; visible work jumps ahead of queued prefetches.
type Job = { key: string; priority: number; run: () => Promise<unknown>; resolve: (value: unknown) => void; reject: (error: unknown) => void }
const queue: Job[] = []
let running = 0
const MAX_REQUESTS = 4

function drain() {
  while (running < MAX_REQUESTS && queue.length) {
    queue.sort((a, b) => b.priority - a.priority)
    const job = queue.shift()!
    running++
    void job.run().then(job.resolve, job.reject).finally(() => { running--; drain() })
  }
}

export function scheduleRow<T>(key: string, visible: boolean, run: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    queue.push({ key, priority: visible ? 1 : 0, run, resolve: (value) => resolve(value as T), reject })
    drain()
  })
}

export function prioritizeRow(key: string, visible: boolean) {
  for (const job of queue) if (job.key === key) job.priority = visible ? 1 : 0
}
