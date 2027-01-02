import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { getActiveCsrfToken, instanceRpc, setActiveCsrfToken } from './auth-api'
import { listNotificationTargets } from './notification-api'
import { getWebPush, testWebPush } from './web-push-api'

describe('notification request deadlines', () => {
  beforeEach(() => {
    setActiveCsrfToken('session')
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    setActiveCsrfToken(null)
  })

  it('cancels a pending read with its caller and skips an already cancelled read', async () => {
    const fetch = vi.fn<typeof window.fetch>(() => new Promise(() => {}))
    vi.stubGlobal('fetch', fetch)
    const caller = new AbortController()
    const read = listNotificationTargets('session', caller.signal)
    const signal = fetch.mock.calls[0][1]?.signal
    caller.abort()
    await expect(read).rejects.toMatchObject({ code: 'transport' })
    expect(signal?.aborted).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
    await expect(getWebPush('session', caller.signal)).rejects.toMatchObject({ code: 'transport' })
    expect(fetch).toHaveBeenCalledOnce()
  })

  it('uses one deadline for headers and body and ignores a late session error', async () => {
    const response = Response.json({})
    let finish!: () => void
    vi.spyOn(response, 'json').mockImplementation(() => new Promise(resolve => {
      finish = () => resolve({ ok: false, error: { code: 'unauthenticated' } })
    }))
    const fetch = vi.fn<typeof window.fetch>(() => new Promise(resolve => setTimeout(() => resolve(response), 10_000)))
    vi.stubGlobal('fetch', fetch)
    const caller = new AbortController()
    const read = instanceRpc('session', { command: 'instance_claim_web_notice', input: { displayId: 'notice' } }, caller.signal)
    const rejected = expect(read).rejects.toMatchObject({ code: 'transport' })
    const signal = fetch.mock.calls[0][1]?.signal
    await vi.advanceTimersByTimeAsync(14_999)
    expect(signal?.aborted).toBe(false)
    await vi.advanceTimersByTimeAsync(1)
    await rejected
    expect(signal?.aborted).toBe(true)
    expect(caller.signal.aborted).toBe(false)
    finish()
    await vi.advanceTimersByTimeAsync(0)
    expect(getActiveCsrfToken()).toBe('session')
  })

  it('gives a Web Push test 35 seconds to reply without repeating it', async () => {
    const fetch = vi.fn<typeof window.fetch>(() => new Promise(() => {}))
    vi.stubGlobal('fetch', fetch)
    const test = testWebPush('session', { id: 'this-browser', revision: 2 }, { password: 'sample' })
    const rejected = expect(test).rejects.toMatchObject({ code: 'transport' })
    const signal = fetch.mock.calls[0][1]?.signal
    await vi.advanceTimersByTimeAsync(34_999)
    expect(signal?.aborted).toBe(false)
    await vi.advanceTimersByTimeAsync(1)
    await rejected
    expect(signal?.aborted).toBe(true)
    expect(fetch).toHaveBeenCalledOnce()
  })
})
