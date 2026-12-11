/* WebAuthn in the browser. moss sends options as JSON with base64url binary fields and wants the credential back
   as JSON with base64url fields. Current browsers convert both ways themselves (`parse...FromJSON`, `toJSON`);
   these helpers do it by hand where they cannot. */

export type OptionsJson = Record<string, unknown>
export type CredentialJson = Record<string, unknown>

/** What a ceremony step gives back. A person who closes the browser prompt is not an error. */
export type CredentialResult =
  | { status: 'ok'; credential: CredentialJson }
  | { status: 'cancelled' }

export function fromBase64url(text: string): ArrayBuffer {
  const base64 = text.replace(/-/g, '+').replace(/_/g, '/')
  const binary = atob(base64 + '='.repeat((4 - (base64.length % 4)) % 4))
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes.buffer
}

export function toBase64url(buffer: ArrayBuffer | ArrayBufferView): string {
  const bytes = buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength)
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

/** moss wraps registration options as `{ publicKey: {...} }`; the inner object is what the browser takes. */
function inner(json: OptionsJson): OptionsJson {
  const wrapped = json.publicKey
  return wrapped && typeof wrapped === 'object' ? (wrapped as OptionsJson) : json
}

const decodeList = (list: unknown): unknown =>
  Array.isArray(list) ? list.map((item: { id: string }) => ({ ...item, id: fromBase64url(item.id) })) : list

/** The options for `navigator.credentials.create()`. The casts below are the JSON boundary: moss sends options of no fixed
    type, and the browser's own parser (or `create()`) throws on a malformed one. */
export function toCreationOptions(json: OptionsJson): PublicKeyCredentialCreationOptions {
  const options = inner(json)
  if (typeof PublicKeyCredential !== 'undefined' && 'parseCreationOptionsFromJSON' in PublicKeyCredential) {
    return PublicKeyCredential.parseCreationOptionsFromJSON(options as unknown as PublicKeyCredentialCreationOptionsJSON)
  }
  const user = options.user as { id: string }
  return {
    ...options,
    challenge: fromBase64url(options.challenge as string),
    user: { ...user, id: fromBase64url(user.id) },
    excludeCredentials: decodeList(options.excludeCredentials),
  } as PublicKeyCredentialCreationOptions
}

/** The options for `navigator.credentials.get()`. */
export function toRequestOptions(json: OptionsJson): PublicKeyCredentialRequestOptions {
  const options = inner(json)
  if (typeof PublicKeyCredential !== 'undefined' && 'parseRequestOptionsFromJSON' in PublicKeyCredential) {
    return PublicKeyCredential.parseRequestOptionsFromJSON(options as unknown as PublicKeyCredentialRequestOptionsJSON)
  }
  return {
    ...options,
    challenge: fromBase64url(options.challenge as string),
    allowCredentials: decodeList(options.allowCredentials),
  } as PublicKeyCredentialRequestOptions
}

/** A credential from `create()` or `get()` as JSON for moss. */
export function credentialToJSON(credential: PublicKeyCredential): CredentialJson {
  if (typeof credential.toJSON === 'function') return { ...credential.toJSON() }
  const response = credential.response
  const out: Record<string, unknown> = { clientDataJSON: toBase64url(response.clientDataJSON) }
  if ('attestationObject' in response) {
    const attestation = response as AuthenticatorAttestationResponse
    out.attestationObject = toBase64url(attestation.attestationObject)
    out.transports = attestation.getTransports?.() ?? []
  } else {
    const assertion = response as AuthenticatorAssertionResponse
    out.authenticatorData = toBase64url(assertion.authenticatorData)
    out.signature = toBase64url(assertion.signature)
    out.userHandle = assertion.userHandle ? toBase64url(assertion.userHandle) : null
  }
  return {
    id: credential.id,
    rawId: toBase64url(credential.rawId),
    type: credential.type,
    authenticatorAttachment: credential.authenticatorAttachment ?? undefined,
    response: out,
    clientExtensionResults: credential.getClientExtensionResults(),
    extensions: credential.getClientExtensionResults(),
  }
}

export const passkeysSupported = (): boolean => typeof window !== 'undefined' && !!window.PublicKeyCredential

/** Whether the browser can offer passkeys in the username field's autofill. */
export async function conditionalSupported(): Promise<boolean> {
  if (!passkeysSupported()) return false
  try {
    return (await PublicKeyCredential.isConditionalMediationAvailable?.()) === true
  } catch {
    return false
  }
}

/** The browser reports "closed the prompt", "timed out" and "this call was aborted" alike. */
export function isCancel(err: unknown): boolean {
  return err instanceof DOMException && (err.name === 'NotAllowedError' || err.name === 'AbortError')
}

/** Asks the authenticator to make a passkey. `options` is `PasskeyCeremony.options` from moss. */
export async function createCredential(options: OptionsJson): Promise<CredentialResult> {
  try {
    const credential = await navigator.credentials.create({ publicKey: toCreationOptions(options) })
    if (!credential) return { status: 'cancelled' }
    return { status: 'ok', credential: credentialToJSON(credential as PublicKeyCredential) }
  } catch (err) {
    if (isCancel(err)) return { status: 'cancelled' }
    throw err
  }
}

/** Asks the authenticator to sign in. `conditional` shows the passkeys in the username field's autofill and waits
    until one is chosen; pass `signal` to stop it. */
export async function getCredential(
  options: OptionsJson,
  { conditional = false, signal }: { conditional?: boolean; signal?: AbortSignal } = {},
): Promise<CredentialResult> {
  try {
    const credential = await navigator.credentials.get({
      publicKey: toRequestOptions(options),
      ...(conditional ? { mediation: 'conditional' as CredentialMediationRequirement } : {}),
      signal,
    })
    if (!credential) return { status: 'cancelled' }
    return { status: 'ok', credential: credentialToJSON(credential as PublicKeyCredential) }
  } catch (err) {
    if (isCancel(err)) return { status: 'cancelled' }
    throw err
  }
}
