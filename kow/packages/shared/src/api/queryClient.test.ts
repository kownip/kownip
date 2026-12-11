import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createQueryClient, shouldRetry } from './queryClient'
import { ApiError, NetworkError } from './request'

const api = (status: number) => new ApiError(status, 'x', 'x')

describe('shouldRetry', () => {
  it('does not retry an answer that will not change', () => {
    for (const status of [400, 401, 403, 404, 409, 429]) expect(shouldRetry(0, api(status))).toBe(false)
  })

  it('retries a 5xx answer twice', () => {
    expect([0, 1, 2].map((n) => shouldRetry(n, api(500)))).toEqual([true, true, false])
  })

  it('retries a server that did not answer twice', () => {
    expect([0, 1, 2].map((n) => shouldRetry(n, new NetworkError('x')))).toEqual([true, true, false])
    expect(shouldRetry(0, new NetworkError('x', 502))).toBe(true)
  })

  it('retries a timeout once', () => {
    expect([0, 1].map((n) => shouldRetry(n, new NetworkError('x', undefined, undefined, true)))).toEqual([true, false])
  })

  it('does not retry an error that is not from a request', () => {
    expect(shouldRetry(0, new Error('x'))).toBe(false)
  })
})

describe('createQueryClient', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('asks once for something that is not there', async () => {
    const queryFn = vi.fn().mockRejectedValue(api(404))
    await expect(createQueryClient().fetchQuery({ queryKey: ['a'], queryFn })).rejects.toThrow()
    expect(queryFn).toHaveBeenCalledTimes(1)
  })

  it('recovers from a server that did not answer', async () => {
    const queryFn = vi.fn().mockRejectedValueOnce(new NetworkError('x')).mockResolvedValue('ok')
    const answer = createQueryClient().fetchQuery({ queryKey: ['a'], queryFn })
    await vi.runAllTimersAsync()
    await expect(answer).resolves.toBe('ok')
    expect(queryFn).toHaveBeenCalledTimes(2)
  })

  it('never sends a mutation twice', async () => {
    const mutationFn = vi.fn().mockRejectedValue(new NetworkError('x'))
    const client = createQueryClient()
    const mutation = client.getMutationCache().build(client, client.defaultMutationOptions({ mutationFn }))
    const sent = expect(mutation.execute(undefined)).rejects.toThrow()
    await vi.runAllTimersAsync()
    await sent
    expect(mutationFn).toHaveBeenCalledTimes(1)
  })
})
