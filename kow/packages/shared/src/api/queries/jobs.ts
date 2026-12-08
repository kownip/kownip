/* Keys of the job-shaped answers. The admin portal reads them. They live here because the viewer's scan button and
   `changed.ts` name them too, and the viewer must not import the portal. */

export const jobsKeys = { all: ['jobs'] as const }
export const jobKeys = { all: ['job'] as const, one: (id: string | undefined) => ['job', id] as const }
export const jobTaskKeys = {
  all: ['job-tasks'] as const,
  list: (jobId: string | undefined, state: string) => ['job-tasks', jobId, state] as const,
}
export const scanKeys = { all: ['scan'] as const, library: (libraryId: string) => ['scan', libraryId] as const }
export const queueKeys = { all: ['queue'] as const }
export const dashboardKeys = { all: ['dashboard'] as const }
