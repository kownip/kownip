/** A CSS time (`150ms`, `.15s`) as a number of milliseconds; 0 when it is not a time. */
export const ms = (time: string): number => parseFloat(time) * (time.trim().endsWith('ms') ? 1 : 1000) || 0

/** The milliseconds of a time token, such as `--dur-fast`. The build rewrites `150ms` as `.15s`, so read a token only with this. */
export const tokenMs = (token: string): number => ms(getComputedStyle(document.documentElement).getPropertyValue(token))
