import { act, renderHook } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { useItemSelection } from './use-item-selection'

type Row = { id: string; label: string }

const rows: Row[] = [
  { id: 'a', label: 'A' },
  { id: 'b', label: 'B' },
  { id: 'c', label: 'C' },
  { id: 'd', label: 'D' },
]

function setup(items = rows, scope = 'drafts:all') {
  return renderHook(({ items, scope }) => useItemSelection(items, scope), {
    initialProps: { items, scope },
  })
}

describe('useItemSelection', () => {
  it('supports explicit enter, toggle, shift range extend, and exit', () => {
    const { result } = setup()
    expect(result.current.active).toBe(false)

    act(() => result.current.enter())
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(0)

    act(() => result.current.toggle('b'))
    expect(result.current.selectedItems.map((r) => r.id)).toEqual(['b'])

    act(() => result.current.extend('d'))
    expect(result.current.selectedItems.map((r) => r.id)).toEqual(['b', 'c', 'd'])
    expect(result.current.allSelected).toBe(false)

    act(() => result.current.toggle('a'))
    expect(result.current.allSelected).toBe(true)

    act(() => result.current.exit())
    expect(result.current.active).toBe(false)
    expect(result.current.count).toBe(0)
  })

  it('auto-exits implicit start() selection when emptied, but stays active after enter() or deselectAll()', () => {
    const { result } = setup()
    act(() => result.current.start('b'))
    expect(result.current.active).toBe(true)
    expect(result.current.selectedItems.map((r) => r.id)).toEqual(['b'])

    act(() => result.current.toggle('b'))
    expect(result.current.active).toBe(false)

    act(() => result.current.start('b'))
    act(() => result.current.deselectAll())
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(0)
  })

  it('resets when scope changes and prunes items that disappear from the list', () => {
    const { result, rerender } = setup()
    act(() => result.current.enter())
    act(() => result.current.selectAll())
    expect(result.current.count).toBe(4)

    rerender({ items: rows.filter((r) => r.id !== 'b'), scope: 'drafts:all' })
    expect(result.current.selectedItems.map((r) => r.id)).toEqual(['a', 'c', 'd'])
    expect(result.current.active).toBe(true)

    rerender({ items: rows, scope: 'drafts:acc-1' })
    expect(result.current.active).toBe(false)
    expect(result.current.count).toBe(0)
  })

  it('enters selection implicitly on selectAll when items exist and ignores empty lists', () => {
    const empty = setup([], 'drafts:all')
    act(() => empty.result.current.selectAll())
    expect(empty.result.current.active).toBe(false)

    const { result } = setup()
    act(() => result.current.selectAll())
    expect(result.current.active).toBe(true)
    expect(result.current.allSelected).toBe(true)

    act(() => result.current.keep(['c']))
    expect(result.current.selectedItems.map((r) => r.id)).toEqual(['c'])

    act(() => result.current.drop(['c']))
    expect(result.current.active).toBe(false)
  })
})
