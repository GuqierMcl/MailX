import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { setActiveCsrfToken, subscribeWebSessionExpired } from '@/features/web-auth/auth-api'
import { HOST_EVENTS } from './mailx-client'
import { SseHub } from './http-client'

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
    // `/api/v1/auth/session` answers 200 with `authenticated: false` once the
    // cookie is gone; the status alone never reports the expiry.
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

  it('reads the expiry from the session envelope, not the HTTP status', async () => {
    // The default probe is what runs in production; the injected one above would
    // hide a wrong reading of `/api/v1/auth/session`.
    const originalFetch = globalThis.fetch
    const expired = vi.fn()
    const stopExpired = subscribeWebSessionExpired(expired)
    globalThis.fetch = vi.fn(() => Promise.resolve(
      new Response(JSON.stringify({ ok: true, data: { authenticated: false, user: null }, requestId: 'r' }), {
        status: 200,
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
    const probe = vi.fn(() => new Promise<{ authenticated: boolean }>((resolve) => { resolveProbe = resolve }))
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

    resolveProbe({ authenticated: false })
    await vi.advanceTimersByTimeAsync(0)
    expect(expired).not.toHaveBeenCalled()

    stop()
    stopAgain()
    stopExpired()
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

    source.emit('ready', messageEvent(JSON.stringify({ reconnected: false, userId: 'u' })))
    expect(resyncs).toHaveLength(1)

    source.emit('ready', messageEvent(JSON.stringify({ reconnected: true, userId: 'u' })))
    expect(resyncs).toHaveLength(2)

    source.emit('ready', messageEvent('not json'))
    expect(resyncs).toHaveLength(2)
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

    // A later open of the same stream is not another gap.
    FakeEventSource.instances[1].emit('open')
    expect(resyncs).toHaveLength(1)
    stopResync()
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
