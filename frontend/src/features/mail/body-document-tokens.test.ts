import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { BODY_TOKEN_GRACE_MS, BODY_TOKEN_MAX_AGE_MS, bodyTokenKey, claimBodyToken, dropBodyToken, parkBodyToken } from './body-document-tokens'

describe('short-lived reuse of body documents', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('hands a parked document to one claimant only and keeps variants apart', () => {
    const client = testClient()
    const key = bodyTokenKey('one', false, undefined, '0:0')
    parkBodyToken(client, key, 'one', 'token-1', Date.now())
    expect(claimBodyToken(client, bodyTokenKey('one', true, undefined, '0:0'))).toBeNull()
    expect(claimBodyToken(client, bodyTokenKey('one', false, 'en', '0:0'))).toBeNull()
    expect(claimBodyToken(client, bodyTokenKey('one', false, undefined, '1:0'))).toBeNull()
    expect(claimBodyToken(client, key)).toEqual({ token: 'token-1', issuedAt: Date.now() })
    expect(claimBodyToken(client, key)).toBeNull()
    // A claimed document belongs to its claimant: the grace period no longer releases it.
    vi.advanceTimersByTime(BODY_TOKEN_GRACE_MS * 2)
    expect(client.releaseBody).not.toHaveBeenCalled()
  })

  it('releases a document nobody claims once the grace period ends', () => {
    const client = testClient()
    const key = bodyTokenKey('one', false, undefined, '0:0')
    parkBodyToken(client, key, 'one', 'token-1', Date.now())
    vi.advanceTimersByTime(BODY_TOKEN_GRACE_MS - 1)
    expect(client.releaseBody).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    expect(client.releaseBody).toHaveBeenCalledExactlyOnceWith('one', 'token-1')
    expect(claimBodyToken(client, key)).toBeNull()
  })

  it('never reuses an old document, and releases one replaced, dropped or evicted', () => {
    const client = testClient()
    const key = bodyTokenKey('one', false, undefined, '0:0')
    parkBodyToken(client, key, 'one', 'old', Date.now() - BODY_TOKEN_MAX_AGE_MS)
    expect(client.releaseBody).toHaveBeenLastCalledWith('one', 'old')
    expect(claimBodyToken(client, key)).toBeNull()

    parkBodyToken(client, key, 'one', 'first', Date.now())
    vi.advanceTimersByTime(BODY_TOKEN_MAX_AGE_MS)
    parkBodyToken(client, key, 'one', 'second', Date.now())
    expect(client.releaseBody).toHaveBeenLastCalledWith('one', 'first')
    dropBodyToken(client, key)
    expect(client.releaseBody).toHaveBeenLastCalledWith('one', 'second')
    expect(claimBodyToken(client, key)).toBeNull()

    for (let index = 0; index < 9; index += 1) {
      parkBodyToken(client, bodyTokenKey(`m${index}`, false, undefined, '0:0'), `m${index}`, `t${index}`, Date.now())
    }
    expect(client.releaseBody).toHaveBeenLastCalledWith('m0', 't0')
    expect(claimBodyToken(client, bodyTokenKey('m0', false, undefined, '0:0'))).toBeNull()
    expect(claimBodyToken(client, bodyTokenKey('m8', false, undefined, '0:0'))?.token).toBe('t8')
  })

  it('does not reuse a document past its age limit even while parked', () => {
    const client = testClient()
    const key = bodyTokenKey('one', false, undefined, '0:0')
    parkBodyToken(client, key, 'one', 'token-1', Date.now() - BODY_TOKEN_MAX_AGE_MS + 10)
    vi.advanceTimersByTime(10)
    expect(claimBodyToken(client, key)).toBeNull()
    expect(client.releaseBody).toHaveBeenCalledExactlyOnceWith('one', 'token-1')
  })
})
