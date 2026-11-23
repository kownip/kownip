/** What each OpenID scope lets an app do, in plain words. Shared by the consent page and Connected apps. */
const WORDS: Record<string, string> = {
  openid: 'know who you are',
  profile: 'see your name and username',
  email: 'see your email address',
  groups: 'see your roles',
}

/** The plain words for one scope. A scope kownip does not know shows as its own name. */
export const scopeWords = (scope: string): string => WORDS[scope] ?? scope

/** Splits a space-separated scope string (as moss stores it) into a list. */
export const splitScopes = (scope: string): string[] => scope.split(/\s+/).filter(Boolean)
