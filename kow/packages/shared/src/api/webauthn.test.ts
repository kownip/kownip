import { afterEach, expect, test, vi } from 'vitest'
import { conditionalSupported, createCredential, credentialToJSON, fromBase64url, getCredential, passkeysSupported, toBase64url, toCreationOptions, toRequestOptions } from './webauthn'

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks() })

const bytes = (...n: number[]) => new Uint8Array(n).buffer
const asArray = (b: ArrayBuffer) => [...new Uint8Array(b)]

test('base64url round-trips bytes that use - and _', () => {
  const data = bytes(251, 255, 254, 1, 2)
  const text = toBase64url(data)
  expect(text).toBe('-__-AQI')
  expect(asArray(fromBase64url(text))).toEqual([251, 255, 254, 1, 2])
})

test('by hand: creation options decode the challenge, user id and excluded ids from the publicKey wrapper', () => {
  vi.stubGlobal('PublicKeyCredential', function () {})
  const out = toCreationOptions({ publicKey: { challenge: 'AQI', rp: { name: 'k' }, user: { id: 'AwQ', name: 'ann', displayName: 'Ann' }, excludeCredentials: [{ type: 'public-key', id: 'BQY' }] } })
  expect(asArray(out.challenge as ArrayBuffer)).toEqual([1, 2])
  expect(asArray(out.user.id as ArrayBuffer)).toEqual([3, 4])
  expect(out.user.name).toBe('ann')
  expect(asArray(out.excludeCredentials![0]!.id as ArrayBuffer)).toEqual([5, 6])
})

test('by hand: request options decode the challenge and allowed ids', () => {
  const out = toRequestOptions({ challenge: 'AQI', rpId: 'kownip.test', allowCredentials: [{ type: 'public-key', id: 'BQY' }] })
  expect(asArray(out.challenge as ArrayBuffer)).toEqual([1, 2])
  expect(out.rpId).toBe('kownip.test')
  expect(asArray(out.allowCredentials![0]!.id as ArrayBuffer)).toEqual([5, 6])
})

test('native: the browser parsers get the inner options', () => {
  const parseCreationOptionsFromJSON = vi.fn(() => ({ native: 'create' }))
  const parseRequestOptionsFromJSON = vi.fn(() => ({ native: 'get' }))
  vi.stubGlobal('PublicKeyCredential', { parseCreationOptionsFromJSON, parseRequestOptionsFromJSON })
  expect(toCreationOptions({ publicKey: { challenge: 'AQI' } })).toEqual({ native: 'create' })
  expect(parseCreationOptionsFromJSON).toHaveBeenCalledWith({ challenge: 'AQI' })
  expect(toRequestOptions({ publicKey: { challenge: 'AQI' }, mediation: 'conditional' })).toEqual({ native: 'get' })
  expect(parseRequestOptionsFromJSON).toHaveBeenCalledWith({ challenge: 'AQI' })
})

test('credentialToJSON uses toJSON when the browser has it', () => {
  expect(credentialToJSON({ toJSON: () => ({ id: 'x' }) } as unknown as PublicKeyCredential)).toEqual({ id: 'x' })
})

test('by hand: an attestation becomes base64url JSON', () => {
  const json = credentialToJSON({
    id: 'abc', rawId: bytes(1, 2), type: 'public-key',
    response: { clientDataJSON: bytes(3), attestationObject: bytes(4), getTransports: () => ['internal'] },
    getClientExtensionResults: () => ({}),
  } as unknown as PublicKeyCredential)
  expect(json).toMatchObject({
    id: 'abc', rawId: 'AQI', type: 'public-key',
    response: { clientDataJSON: 'Aw', attestationObject: 'BA', transports: ['internal'] },
    extensions: {},
  })
})

test('by hand: an assertion becomes base64url JSON, with a null user handle kept', () => {
  const json = credentialToJSON({
    id: 'abc', rawId: bytes(1, 2), type: 'public-key',
    response: { clientDataJSON: bytes(3), authenticatorData: bytes(4), signature: bytes(5), userHandle: null },
    getClientExtensionResults: () => ({}),
  } as unknown as PublicKeyCredential)
  expect(json).toMatchObject({ response: { clientDataJSON: 'Aw', authenticatorData: 'BA', signature: 'BQ', userHandle: null } })
})

test('support checks', async () => {
  expect(passkeysSupported()).toBe(false)
  expect(await conditionalSupported()).toBe(false)
  vi.stubGlobal('PublicKeyCredential', Object.assign(function () {}, { isConditionalMediationAvailable: async () => true }))
  expect(passkeysSupported()).toBe(true)
  expect(await conditionalSupported()).toBe(true)
  vi.stubGlobal('PublicKeyCredential', function () {})
  expect(await conditionalSupported()).toBe(false)
})

test('a closed prompt or an abort is "cancelled", not an error; other errors pass through', async () => {
  vi.stubGlobal('PublicKeyCredential', function () {})
  const credentials = { create: vi.fn(), get: vi.fn() }
  vi.stubGlobal('navigator', { credentials })
  credentials.create.mockRejectedValueOnce(new DOMException('no', 'NotAllowedError'))
  expect(await createCredential({ challenge: 'AQI', user: { id: 'AQ' } })).toEqual({ status: 'cancelled' })
  credentials.get.mockRejectedValueOnce(new DOMException('stop', 'AbortError'))
  expect(await getCredential({ challenge: 'AQI' })).toEqual({ status: 'cancelled' })
  credentials.get.mockRejectedValueOnce(new DOMException('dup', 'InvalidStateError'))
  await expect(getCredential({ challenge: 'AQI' })).rejects.toThrow('dup')
})

test('getCredential passes conditional mediation and the signal, and answers the credential JSON', async () => {
  vi.stubGlobal('PublicKeyCredential', function () {})
  const get = vi.fn<(options: unknown) => Promise<unknown>>(async () => ({ toJSON: () => ({ id: 'c' }) }))
  vi.stubGlobal('navigator', { credentials: { get } })
  const signal = new AbortController().signal
  expect(await getCredential({ challenge: 'AQI' }, { conditional: true, signal })).toEqual({ status: 'ok', credential: { id: 'c' } })
  expect(get).toHaveBeenCalledWith(expect.objectContaining({ mediation: 'conditional', signal }))
  await getCredential({ challenge: 'AQI' })
  expect(get.mock.calls[1]![0]).not.toHaveProperty('mediation')
})
