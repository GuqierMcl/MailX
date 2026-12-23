import { fireEvent, render, screen } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { withTitleBar } from '@/test/title-bar'
import { NAV_DEFAULT, NAV_SNAP } from './nav-width'
import { ShellLayout } from './shell-layout'

function renderRail() {
  render(withTitleBar(
    <ShellLayout navLabel="导航" nav={<p>菜单</p>} rail={<p>图标</p>} navWidth={NAV_DEFAULT} navCollapsed={false} onNavChange={vi.fn()}>
      <p>内容</p>
    </ShellLayout>,
  ))
  const nav = screen.getByRole('navigation', { name: '导航' })
  const handle = screen.getByRole('separator', { name: '调整侧边栏宽度' })
  handle.setPointerCapture = () => undefined
  const panel = (text: string) => screen.getByText(text).closest('[data-slot="nav-rail-panel"]')
  return { nav, handle, panel }
}

describe('NavRail motion', () => {
  it('marks the incoming panel on a toggle but not on initial mount', () => {
    const { nav, panel } = renderRail()
    expect(nav).not.toHaveAttribute('data-resizing')
    expect(panel('菜单')).not.toHaveAttribute('data-enter')

    fireEvent.click(screen.getByRole('button', { name: '收起侧边栏' }))
    expect(panel('图标')).toHaveAttribute('data-enter', 'rail')
    fireEvent.click(screen.getByRole('button', { name: '展开侧边栏' }))
    expect(panel('菜单')).toHaveAttribute('data-enter', 'sidebar')
  })

  it('marks the entire drag and skips entrance animations when snapping in either direction', () => {
    const { nav, handle, panel } = renderRail()
    fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: NAV_DEFAULT })
    expect(nav).toHaveAttribute('data-resizing', 'true')

    fireEvent.pointerMove(handle, { pointerId: 1, clientX: NAV_SNAP - 1 })
    expect(nav).toHaveAttribute('data-resizing', 'true')
    expect(panel('图标')).not.toHaveAttribute('data-enter')
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: NAV_DEFAULT })
    expect(panel('菜单')).not.toHaveAttribute('data-enter')

    fireEvent.pointerUp(handle, { pointerId: 1 })
    expect(nav).not.toHaveAttribute('data-resizing')
    expect(panel('菜单')).not.toHaveAttribute('data-enter')
  })

  it.each(['pointerCancel', 'lostPointerCapture'] as const)('clears the resize marker on %s', (end) => {
    const { nav, handle } = renderRail()
    fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: NAV_DEFAULT })
    expect(nav).toHaveAttribute('data-resizing', 'true')
    fireEvent[end](handle, { pointerId: 1 })
    expect(nav).not.toHaveAttribute('data-resizing')
  })
})
