import { afterEach, describe, expect, it, vi } from 'vitest'
import { randomUuid } from './uuid'

describe('randomUuid', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('prefers the native UUID generator', () => {
    const id = '00000000-0000-4000-8000-000000000001'
    vi.stubGlobal('crypto', { randomUUID: () => id, getRandomValues: vi.fn() })
    expect(randomUuid()).toBe(id)
    expect(crypto.getRandomValues).not.toHaveBeenCalled()
  })

  it('sets the v4 version and variant bits and preserves the other random bits', () => {
    vi.stubGlobal('crypto', {
      getRandomValues(bytes: Uint8Array) {
        bytes.set([0, 1, 2, 3, 4, 5, 0xf6, 7, 0xff, 9, 10, 11, 12, 13, 14, 15])
        return bytes
      },
    })
    expect(randomUuid()).toBe('00010203-0405-4607-bf09-0a0b0c0d0e0f')
  })

  it('fails if no secure random source is available', () => {
    vi.stubGlobal('crypto', undefined)
    expect(() => randomUuid()).toThrow('Secure random values are unavailable')
  })
})
