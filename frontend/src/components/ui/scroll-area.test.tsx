import { useState } from 'react'
import { act, render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { ScrollArea } from './scroll-area'

function assertNoOuterFocusRingClasses(viewport: HTMLElement) {
  const classes = viewport.className.trim().split(/\s+/)
  expect(classes).toContain('outline-none')
  expect(classes.some((token) => token.startsWith('focus-visible:ring'))).toBe(false)
  expect(classes.some((token) => token.startsWith('focus-visible:outline'))).toBe(false)
  expect(classes).not.toContain('transition-[color,box-shadow]')
}

function OptimisticListHarness() {
  const [rows, setRows] = useState([
    { id: 'mail-1', subject: 'First message' },
    { id: 'mail-2', subject: 'Second message' },
  ])

  return (
    <div className="flex h-64 flex-col">
      <div data-slot="list-header" className="h-12 shrink-0">收件箱</div>
      <ScrollArea className="min-h-0 flex-1">
        <div role="list" aria-label="邮件列表">
          {rows.map((row) => (
            <div key={row.id} role="listitem">
              <span>{row.subject}</span>
              <button
                type="button"
                aria-label={`删除 ${row.subject}`}
                onClick={() => setRows((current) => current.filter((item) => item.id !== row.id))}
              >
                删除
              </button>
            </div>
          ))}
        </div>
      </ScrollArea>
    </div>
  )
}

describe('ScrollArea viewport focus styling (#931)', () => {
  it('retains outline-none without outer focus-visible ring or outline classes', () => {
    render(
      <ScrollArea>
        <div>content</div>
      </ScrollArea>,
    )

    const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')
    expect(viewport).not.toBeNull()
    expect(viewport).toHaveClass('size-full', 'rounded-[inherit]', 'outline-none')
    assertNoOuterFocusRingClasses(viewport!)
  })

  it('renders cleanly with no outer viewport ring classes when a focused row action unmounts', async () => {
    const user = userEvent.setup()
    render(<OptimisticListHarness />)

    const deleteFirst = screen.getByRole('button', { name: '删除 First message' })
    act(() => {
      deleteFirst.focus()
    })
    expect(deleteFirst).toHaveFocus()

    await user.click(deleteFirst)

    expect(screen.queryByText('First message')).not.toBeInTheDocument()
    expect(screen.getByText('Second message')).toBeInTheDocument()

    const viewport = screen
      .getByRole('list', { name: '邮件列表' })
      .closest<HTMLElement>('[data-slot="scroll-area-viewport"]')
    expect(viewport).not.toBeNull()

    // Simulate Blink/WebKit transferring focus to the scrollable viewport when the focused child unmounts.
    act(() => {
      viewport!.focus()
    })
    assertNoOuterFocusRingClasses(viewport!)

    const deleteSecond = screen.getByRole('button', { name: '删除 Second message' })
    act(() => {
      deleteSecond.focus()
    })
    expect(deleteSecond).toHaveFocus()
  })
})
