/* Keys of the issues that users send. The admin portal reads them; they live here because the error dialog marks them
   old after it sends one, and shared must not import the portal. */

export const issuesKeys = { all: ['issues'] as const, list: (status: string) => ['issues', status] as const }
export const issueKeys = { all: ['issue'] as const, one: (id: string | undefined) => ['issue', id] as const }
export const issueSummaryKeys = { all: ['issue-summary'] as const }
