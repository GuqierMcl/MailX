import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { setActiveCsrfToken, subscribeWebSessionExpired } from '@/features/web-auth/auth-api'
import { HOST_EVENTS } from './mailx-client'
import { createHttpClient, SseHub, subscribeWebInitialOpen, subscribeWebNewMail, subscribeWebNotice, type SseHubOptions } from './http-client'

class FakeEventSource {
  static CONNECTING = 0
  static OPEN = 1
  static CLOSED = 2
  static instances: FakeEventSource[] = []

  readyState = FakeEventSource.OPEN
  url: string
  private listeners = new Map<string, Set<(event: unknown) => void>>()

  constructor(url: string) {
    this.url = url
    FakeEventSource.instances.push(this)
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    let set = this.listeners.get(type)
    if (!set) {
      set = new Set()
      this.listeners.set(type, set)
    }
    set.add(listener)
  }

  emit(type: string, event: unknown = {}): void {
    this.listeners.get(type)?.forEach((listener) => listener(event))
  }

  close(): void {
    this.readyState = FakeEventSource.CLOSED
  }
}

const originalEventSource = globalThis.EventSource

function messageEvent(data: string): MessageEvent {
  return { data } as MessageEvent
}

describe('SseHub', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    FakeEventSource.instances = []
    globalThis.EventSource = FakeEventSource as unknown as typeof EventSource
  })

  afterEach(() => {
    vi.useRealTimers()
    setActiveCsrfToken(null)
    globalThis.EventSource = originalEventSource
  })

  it('checks the preload once and delivers each later gap to the active client listeners', () => {
    const client = createHttpClient()
    const initial = vi.fn()
    const removed = vi.fn()
    const first = vi.fn()
    const second = vi.fn()
    const unwatch = subscribeWebInitialOpen(client, initial)
    subscribeWebInitialOpen(client, removed)?.()
    expect(FakeEventSource.instances).toHaveLength(0)

    const stopFirst = client.onResync(first)
    const stopSecond = client.onResync(second)
    expect(FakeEventSource.instances).toHaveLength(1)
    const source = FakeEventSource.instances[0]
    source.emit('open')
    source.emit('ready', messageEvent(JSON.stringify({ reconnected: false })))
    expect(initial).toHaveBeenCalledOnce()
    expect(removed).not.toHaveBeenCalled()
    expect(first).not.toHaveBeenCalled()
    expect(second).not.toHaveBeenCalled()

    source.readyState = FakeEventSource.CONNECTING
    source.emit('error')
    source.readyState = FakeEventSource.OPEN
    source.emit('open')
    source.emit('ready', messageEvent(JSON.stringify({ reconnected: true })))
    expect(first).toHaveBeenCalledOnce()
    expect(second).toHaveBeenCalledOnce()
    stopFirst()
    source.emit('resync')
    expect(first).toHaveBeenCalledOnce()
    expect(second).toHaveBeenCalledTimes(2)
    expect(initial).toHaveBeenCalledOnce()
    unwatch?.()
    stopSecond()
    expect(source.readyState).toBe(FakeEventSource.CLOSED)
  })

  it('reconnects after the browser gives up, then asks for a resync', () => {
    const hub = new SseHub()
    const resyncs: unknown[] = []
    const stop = hub.subscribe(HOST_EVENTS.resync, (payload) => resyncs.push(payload))

    expect(FakeEventSource.instances).toHaveLength(1)
    const first = FakeEventSource.instances[0]
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')

    expect(FakeEventSource.instances).toHaveLength(1)
    vi.advanceTimersByTime(1_000)
    expect(FakeEventSource.instances).toHaveLength(2)

    // A fresh stream carries no Last-Event-ID, so the reopen itself is the
    // signal that state may have been missed.
    FakeEventSource.instances[1].emit('open')
    expect(resyncs).toHaveLength(1)
    stop()
  })

  it('backs off while reconnects keep failing', () => {
    const hub = new SseHub({ probeSession: () => Promise.resolve({ authenticated: true }) })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)

    for (const [attempt, delay] of [1_000, 2_000, 4_000].entries()) {
      const current = FakeEventSource.instances.at(-1)!
      current.readyState = FakeEventSource.CLOSED
      current.emit('error')
      vi.advanceTimersByTime(delay - 1)
      expect(FakeEventSource.instances, `before attempt ${attempt + 1}`).toHaveLength(attempt + 1)
      vi.advanceTimersByTime(1)
      expect(FakeEventSource.instances, `after attempt ${attempt + 1}`).toHaveLength(attempt + 2)
    }
    stop()
  })

  it('expires the session when the closed stream probes an unauthenticated session, and stops reconnecting', async () => {
    const probe = vi.fn(() => Promise.resolve({ authenticated: false }))
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    const hub = new SseHub({ probeSession: probe })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)

    const first = FakeEventSource.instances[0]
    first.emit('open')
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')
    await vi.advanceTimersByTimeAsync(0)

    expect(probe).toHaveBeenCalledTimes(1)
    expect(expired).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(60_000)
    expect(FakeEventSource.instances).toHaveLength(1)
    expect(probe).toHaveBeenCalledTimes(1)

    stop()
    stopExpired()
  })

  it('reconnects when an expiry probe belongs to the session before a rotation', async () => {
    setActiveCsrfToken('initial')
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    const hub = new SseHub({ probeSession: async () => ({ authenticated: false }) })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)
    const first = FakeEventSource.instances[0]
    first.emit('open')
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')
    setActiveCsrfToken('rotated')
    await vi.advanceTimersByTimeAsync(1_000)
    expect(expired).not.toHaveBeenCalled()
    expect(FakeEventSource.instances).toHaveLength(2)
    stop()
    stopExpired()
  })

  it('keeps the backoff when the closed stream probes a live session', async () => {
    const probe = vi.fn(() => Promise.resolve({ authenticated: true }))
    const hub = new SseHub({ probeSession: probe })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)

    const first = FakeEventSource.instances[0]
    first.emit('open')
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')
    await vi.advanceTimersByTimeAsync(0)

    expect(probe).toHaveBeenCalledTimes(1)
    expect(FakeEventSource.instances).toHaveLength(1)

    await vi.advanceTimersByTimeAsync(1_000)
    expect(FakeEventSource.instances).toHaveLength(2)

    // The next failed attempt probes again and still waits its full backoff.
    FakeEventSource.instances[1].readyState = FakeEventSource.CLOSED
    FakeEventSource.instances[1].emit('error')
    await vi.advanceTimersByTimeAsync(0)
    expect(probe).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(1_999)
    expect(FakeEventSource.instances).toHaveLength(2)
    await vi.advanceTimersByTimeAsync(1)
    expect(FakeEventSource.instances).toHaveLength(3)

    stop()
  })

  it('keeps new subscribers behind the closed stream probe and resyncs them together after backoff', async () => {
    let finish!: (verdict: { authenticated: boolean }) => void
    const probe = new Promise<{ authenticated: boolean }>((resolve) => { finish = resolve })
    const hub = new SseHub({ probeSession: () => probe })
    const existing = vi.fn()
    const added = vi.fn()
    const stop = hub.subscribe(HOST_EVENTS.resync, existing)
    const first = FakeEventSource.instances[0]
    first.emit('open')
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')

    const stopAdded = hub.subscribe(HOST_EVENTS.resync, added)
    expect(FakeEventSource.instances).toHaveLength(1)
    finish({ authenticated: true })
    await vi.advanceTimersByTimeAsync(0)
    const stopSync = hub.subscribe(HOST_EVENTS.syncState, vi.fn())
    await vi.advanceTimersByTimeAsync(999)
    expect(FakeEventSource.instances).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(FakeEventSource.instances).toHaveLength(2)
    const resumed = FakeEventSource.instances[1]
    resumed.emit('open')
    resumed.emit('ready', messageEvent(JSON.stringify({ reconnected: false })))
    expect(existing).toHaveBeenCalledOnce()
    expect(added).toHaveBeenCalledOnce()
    stopSync()
    stopAdded()
    stop()
  })

  it('honors a rejected closed stream probe even if another listener joined', async () => {
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    const hub = new SseHub({ probeSession: async () => ({ authenticated: false }) })
    const stop = hub.subscribe(HOST_EVENTS.resync, vi.fn())
    const first = FakeEventSource.instances[0]
    first.emit('open')
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')
    const stopAdded = hub.subscribe(HOST_EVENTS.syncState, vi.fn())
    await vi.advanceTimersByTimeAsync(60_000)
    stopExpired()
    stopAdded()
    stop()
    expect(expired).toHaveBeenCalledOnce()
    expect(FakeEventSource.instances).toHaveLength(1)
  })

  it.each([
    ['unauthenticated', 401],
    ['csrf_invalid', 403],
  ] as const)('recognizes a rejected startup probe (%s) on reconnect', async (code, status) => {
    const originalFetch = globalThis.fetch
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    globalThis.fetch = vi.fn(() => Promise.resolve(
      new Response(JSON.stringify({ ok: false, error: { code }, requestId: 'r' }), {
        status,
        headers: { 'Content-Type': 'application/json' },
      }),
    )) as unknown as typeof fetch
    try {
      const hub = new SseHub()
      const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)
      FakeEventSource.instances[0].emit('open')
      FakeEventSource.instances[0].readyState = FakeEventSource.CLOSED
      FakeEventSource.instances[0].emit('error')
      await vi.advanceTimersByTimeAsync(0)

      expect(globalThis.fetch).toHaveBeenCalledExactlyOnceWith('/api/v1/startup', expect.objectContaining({ credentials: 'same-origin' }))
      expect(expired).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(60_000)
      expect(FakeEventSource.instances).toHaveLength(1)
      stop()
    } finally {
      globalThis.fetch = originalFetch
      stopExpired()
    }
  })

  it('treats an unreadable probe as alive rather than logging the user out', async () => {
    const originalFetch = globalThis.fetch
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    globalThis.fetch = vi.fn(() => Promise.resolve(
      new Response('<html>Bad Gateway</html>', { status: 502 }),
    )) as unknown as typeof fetch
    try {
      const hub = new SseHub()
      const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)
      FakeEventSource.instances[0].emit('open')
      FakeEventSource.instances[0].readyState = FakeEventSource.CLOSED
      FakeEventSource.instances[0].emit('error')
      await vi.advanceTimersByTimeAsync(0)

      expect(expired).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(1_000)
      expect(FakeEventSource.instances).toHaveLength(2)
      stop()
    } finally {
      globalThis.fetch = originalFetch
      stopExpired()
    }
  })

  it('ignores a probe that answers after a newer connection started', async () => {
    let resolveProbe: (value: { authenticated: boolean }) => void = () => undefined
    const probe = vi.fn(async () => ({ authenticated: true }))
      .mockReturnValueOnce(new Promise((resolve) => { resolveProbe = resolve }))
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    const hub = new SseHub({ probeSession: probe })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)

    FakeEventSource.instances[0].emit('open')
    FakeEventSource.instances[0].readyState = FakeEventSource.CLOSED
    FakeEventSource.instances[0].emit('error')
    await vi.advanceTimersByTimeAsync(0)

    // The user signs in again while the old probe is still in flight.
    hub.close()
    const stopAgain = hub.subscribe(HOST_EVENTS.resync, () => undefined)
    FakeEventSource.instances[1].emit('open')
    FakeEventSource.instances[1].readyState = FakeEventSource.CLOSED
    FakeEventSource.instances[1].emit('error')
    await vi.advanceTimersByTimeAsync(1_000)
    expect(probe).toHaveBeenCalledTimes(2)
    expect(FakeEventSource.instances).toHaveLength(3)

    resolveProbe({ authenticated: false })
    await vi.advanceTimersByTimeAsync(0)
    expect(expired).not.toHaveBeenCalled()

    stop()
    stopAgain()
    stopExpired()
  })

  it('ignores a startup failure from a gap the browser has already recovered from', async () => {
    const startup = {
      state: 'failed', revision: 1, canRetry: true,
      error: { code: 'storageUnavailable', field: null, message: '' },
    } as const
    const probe = vi.fn(async () => ({ authenticated: true, startup }))
    const hub = new SseHub({ probeSession: probe })
    const interrupted = vi.fn()
    const unwatch = hub.onStartupInterruption(interrupted)
    const stop = hub.subscribe(HOST_EVENTS.resync, vi.fn())
    const source = FakeEventSource.instances[0]
    source.emit('open')
    source.readyState = FakeEventSource.CONNECTING
    source.emit('error')
    source.readyState = FakeEventSource.OPEN
    source.emit('open')
    await vi.advanceTimersByTimeAsync(0)
    expect(probe).toHaveBeenCalledOnce()
    expect(interrupted).not.toHaveBeenCalled()
    stop()
    unwatch()
  })

  it('uses the reconnect backoff while stopping and reports a failed restart on the next connection', async () => {
    const failure = {
      state: 'failed', revision: 1, canRetry: true,
      error: { code: 'internal', field: null, message: '' },
    } as const
    const stopping = {
      state: 'failed', revision: 9, canRetry: false,
      error: { code: 'coreNotReady', field: null, message: '' },
    } as const
    const probe = vi.fn<NonNullable<SseHubOptions['probeSession']>>()
      .mockResolvedValueOnce({ authenticated: true, startup: stopping })
      .mockResolvedValueOnce({ authenticated: true, startup: failure })
    const hub = new SseHub({ probeSession: probe })
    const interrupted = vi.fn()
    const unwatch = hub.onStartupInterruption(interrupted)
    const stop = hub.subscribe(HOST_EVENTS.resync, vi.fn())
    const first = FakeEventSource.instances[0]
    first.emit('open')
    await vi.advanceTimersByTimeAsync(60_000)
    expect(probe).not.toHaveBeenCalled()
    first.readyState = FakeEventSource.CLOSED
    first.emit('error')
    await vi.advanceTimersByTimeAsync(1_000)
    expect(interrupted).not.toHaveBeenCalled()
    const second = FakeEventSource.instances[1]
    second.readyState = FakeEventSource.CLOSED
    second.emit('error')
    await vi.advanceTimersByTimeAsync(0)
    expect(interrupted).toHaveBeenCalledExactlyOnceWith(failure)
    stop()
    unwatch()
    await vi.advanceTimersByTimeAsync(60_000)
    expect(probe).toHaveBeenCalledTimes(2)
    expect(FakeEventSource.instances).toHaveLength(2)
  })

  it('does not probe a stream that never opened', async () => {
    const probe = vi.fn(() => Promise.resolve({ authenticated: false }))
    const hub = new SseHub({ probeSession: probe })
    const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)

    FakeEventSource.instances[0].readyState = FakeEventSource.CLOSED
    FakeEventSource.instances[0].emit('error')
    await vi.advanceTimersByTimeAsync(1_000)

    expect(probe).not.toHaveBeenCalled()
    expect(FakeEventSource.instances).toHaveLength(2)
    stop()
  })

  it('resyncs when the server reports a lagged broadcast or a resumed stream', () => {
    const hub = new SseHub()
    const resyncs: unknown[] = []
    const stop = hub.subscribe(HOST_EVENTS.resync, (payload) => resyncs.push(payload))
    const source = FakeEventSource.instances[0]

    source.emit('resync')
    expect(resyncs).toHaveLength(1)

    source.emit('ready', messageEvent(JSON.stringify({ reconnected: false })))
    expect(resyncs).toHaveLength(1)

    source.emit('ready', messageEvent(JSON.stringify({ reconnected: true })))
    expect(resyncs).toHaveLength(2)

    source.emit('ready', messageEvent(JSON.stringify({ reconnected: true })))
    source.emit('ready', messageEvent('not json'))
    expect(resyncs).toHaveLength(2)
    stop()
  })

  it('resyncs once per browser reconnect even before the first event ID', () => {
    const hub = new SseHub()
    const resync = vi.fn()
    const stop = hub.subscribe(HOST_EVENTS.resync, resync)
    const source = FakeEventSource.instances[0]
    source.emit('open')
    for (const reconnected of [false, true]) {
      source.readyState = FakeEventSource.CONNECTING
      source.emit('error')
      source.readyState = FakeEventSource.OPEN
      source.emit('open')
      source.emit('ready', messageEvent(JSON.stringify({ reconnected })))
      expect(resync).toHaveBeenCalledTimes(1)
      resync.mockClear()
    }
    stop()
  })

  it('resyncs when the stream reopens after every subscriber went away', () => {
    const hub = new SseHub()
    const resyncs: unknown[] = []
    const stopFirst = hub.subscribe(HOST_EVENTS.settingsChanged, () => undefined)
    FakeEventSource.instances[0].emit('open')

    // Ordinary unmount: the hub closes the stream while nothing is subscribed.
    stopFirst()
    expect(FakeEventSource.instances).toHaveLength(1)

    const stopResync = hub.subscribe(HOST_EVENTS.resync, (payload) => resyncs.push(payload))
    expect(FakeEventSource.instances).toHaveLength(2)
    FakeEventSource.instances[1].emit('open')
    expect(resyncs).toHaveLength(1)

    // Late frames from the retired connection belong to the previous stream.
    FakeEventSource.instances[0].emit('resync')
    FakeEventSource.instances[0].emit('ready', messageEvent(JSON.stringify({ reconnected: true })))
    expect(resyncs).toHaveLength(1)

    // A later open of the same stream is not another gap.
    FakeEventSource.instances[1].emit('open')
    expect(resyncs).toHaveLength(1)
    stopResync()
  })

  it('isolates managed notices from the legacy new-mail subscription', () => {
    const client = createHttpClient()
    const received = vi.fn()
    const stop = subscribeWebNewMail(client, received)
    const notice = vi.fn()
    const stopNotices = subscribeWebNotice(client, notice)
    const source = FakeEventSource.instances[0]
    source.emit('mailx-notice', messageEvent('{'))
    for (const decision of ['push', 'countOnly', 'silent']) {
      source.emit('mailx-notice', messageEvent(JSON.stringify({ version: 1, decision })))
    }
    source.emit('resync')
    expect(received).not.toHaveBeenCalled()

    // Extra envelope fields cannot suppress a preview in older pages.
    const payload = { accountId: 'a', accountName: 'Test', count: 1, messages: [] }
    const frame = { event: 'mailx://new-mail', payload, decision: 'silent' }
    source.emit('mailx-state', messageEvent(JSON.stringify(frame)))
    expect(received).toHaveBeenCalledExactlyOnceWith(payload)
    expect(notice.mock.calls).toEqual(['push', 'countOnly', 'silent'].map(decision => [{ version: 1, decision }]))
    stopNotices?.()
    stop()
  })

  it('still forwards state frames and drops a pending reconnect when everyone unsubscribes', () => {
    const hub = new SseHub()
    const settings: unknown[] = []
    const stopSettings = hub.subscribe(HOST_EVENTS.settingsChanged, (payload) => settings.push(payload))
    const stopOther = hub.subscribe('mailx://other', () => undefined)

    FakeEventSource.instances[0].emit(
      'mailx-state',
      messageEvent(JSON.stringify({ event: HOST_EVENTS.settingsChanged, payload: { revision: 3 } })),
    )
    expect(settings).toEqual([{ revision: 3 }])

    FakeEventSource.instances[0].readyState = FakeEventSource.CLOSED
    FakeEventSource.instances[0].emit('error')
    stopSettings()
    stopOther()

    vi.advanceTimersByTime(60_000)
    expect(FakeEventSource.instances).toHaveLength(1)
  })

  it('disconnects after background grace period, resyncs on return, and unbinds listener on close', () => {
    let visibilityState: DocumentVisibilityState = 'visible'
    const originalDescriptor = Object.getOwnPropertyDescriptor(document, 'visibilityState')
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      get: () => visibilityState,
    })
    try {
      const hub = new SseHub({ hiddenDisconnectGraceMs: 5_000 })
      const resyncs: unknown[] = []
      const stop = hub.subscribe(HOST_EVENTS.resync, (payload) => resyncs.push(payload))
      const first = FakeEventSource.instances[0]
      first.emit('open')

      visibilityState = 'hidden'
      document.dispatchEvent(new Event('visibilitychange'))
      vi.advanceTimersByTime(4_999)
      expect(first.readyState).toBe(FakeEventSource.OPEN)

      vi.advanceTimersByTime(1)
      expect(first.readyState).toBe(FakeEventSource.CLOSED)

      visibilityState = 'visible'
      document.dispatchEvent(new Event('visibilitychange'))
      expect(FakeEventSource.instances).toHaveLength(2)
      FakeEventSource.instances[1].emit('open')
      expect(resyncs).toHaveLength(1)

      const removeSpy = vi.spyOn(document, 'removeEventListener')
      stop()
      expect(removeSpy).toHaveBeenCalledWith('visibilitychange', expect.any(Function))
      removeSpy.mockRestore()
    } finally {
      if (originalDescriptor) {
        Object.defineProperty(document, 'visibilityState', originalDescriptor)
      } else {
        delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState
      }
    }
  })

  it('cancels hidden disconnect on quick return, pauses tabs opened hidden, and ignores in-flight probes once paused', async () => {
    let visibilityState: DocumentVisibilityState = 'hidden'
    const originalDescriptor = Object.getOwnPropertyDescriptor(document, 'visibilityState')
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      get: () => visibilityState,
    })
    try {
      let resolveProbe: (value: { authenticated: boolean }) => void = () => undefined
      const probe = vi.fn(() => new Promise<{ authenticated: boolean }>((resolve) => { resolveProbe = resolve }))
      const hub = new SseHub({ hiddenDisconnectGraceMs: 5_000, probeSession: probe })
      const stop = hub.subscribe(HOST_EVENTS.resync, () => undefined)
      const first = FakeEventSource.instances[0]
      first.emit('open')

      // Returning before grace expires keeps the original stream open.
      vi.advanceTimersByTime(3_000)
      visibilityState = 'visible'
      document.dispatchEvent(new Event('visibilitychange'))
      vi.advanceTimersByTime(5_000)
      expect(first.readyState).toBe(FakeEventSource.OPEN)
      expect(FakeEventSource.instances).toHaveLength(1)

      // Hide again while a close probe is already in flight; once paused, the resolved probe must not reconnect.
      visibilityState = 'hidden'
      document.dispatchEvent(new Event('visibilitychange'))
      first.readyState = FakeEventSource.CLOSED
      first.emit('error')
      await vi.advanceTimersByTimeAsync(0)
      expect(probe).toHaveBeenCalledTimes(1)

      await vi.advanceTimersByTimeAsync(5_000)
      resolveProbe({ authenticated: true })
      await vi.advanceTimersByTimeAsync(60_000)
      expect(FakeEventSource.instances).toHaveLength(1)

      visibilityState = 'visible'
      document.dispatchEvent(new Event('visibilitychange'))
      expect(FakeEventSource.instances).toHaveLength(2)
      stop()
    } finally {
      if (originalDescriptor) {
        Object.defineProperty(document, 'visibilityState', originalDescriptor)
      } else {
        delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState
      }
    }
  })
})
