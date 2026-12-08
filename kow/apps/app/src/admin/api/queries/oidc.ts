/* Keys of the OIDC clients. Each request is written once, in its hook; the keys are here because a save marks the
   list and the claims preview old. */
export const oidcKeys = {
  all: ['oidc'] as const,
  clients: ['oidc', 'clients'] as const,
  secrets: (clientId: string) => ['oidc', 'secrets', clientId] as const,
  previews: ['oidc', 'preview'] as const,
  preview: (clientId: string, userId: string | undefined) => ['oidc', 'preview', clientId, userId] as const,
}
