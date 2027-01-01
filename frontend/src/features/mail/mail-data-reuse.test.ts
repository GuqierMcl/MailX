import { describe, expect, it } from 'vitest'
import { reuseUnchanged, sameJsonValue } from './mail-data-reuse'

describe('mail data reuse', () => {
  it('keeps the previous object when the refreshed copy is structurally equal', () => {
    const before = [{ id: 'a', nested: { value: 1 }, list: [1, 2] }]
    const after = [{ id: 'a', nested: { value: 1 }, list: [1, 2] }]
    expect(after[0]).not.toBe(before[0])
    const reused = reuseUnchanged(before, after)
    expect(reused[0]).toBe(before[0])
  })

  it('takes the fresh object when any field changed', () => {
    const before = [{ id: 'a', nested: { value: 1 } }]
    const after = [{ id: 'a', nested: { value: 2 } }]
    expect(reuseUnchanged(before, after)[0]).toBe(after[0])
  })

  it('takes the fresh object for an id that was not listed before', () => {
    const before = [{ id: 'a', value: 1 }]
    const after = [{ id: 'a', value: 1 }, { id: 'b', value: 1 }]
    const reused = reuseUnchanged(before, after)
    expect(reused[0]).toBe(before[0])
    expect(reused[1]).toBe(after[1])
  })

  it('compares arrays by value and length', () => {
    expect(sameJsonValue([1, [2]], [1, [2]])).toBe(true)
    expect(sameJsonValue([1, 2], [1, 2, 3])).toBe(false)
    expect(sameJsonValue({ a: 1 }, { a: 1, b: undefined })).toBe(false)
  })
})
