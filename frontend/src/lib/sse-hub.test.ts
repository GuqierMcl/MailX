import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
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
    const hub = new SseHub()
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
})
