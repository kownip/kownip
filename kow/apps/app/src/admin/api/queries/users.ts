/* Keys of the directory (users with their roles and access) and of the plain user list. Each request is written once,
   in its hook; the keys are here because one edit marks both old. */
export const userKeys = { directory: ['directory'] as const, all: ['users'] as const, list: ['users', 'list'] as const }
