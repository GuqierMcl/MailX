import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { AppearancePane } from './appearance-pane'

async function renderAppearance(client = createMockClient()) {
  render(<AppearancePane client={client} />)
  const section = await screen.findByText('侧边栏')
  return {
    client,
    root: section.closest('[data-slot="sidebar-customization"]') as HTMLElement,
  }
}

describe('AppearancePane sidebar customization', () => {
  it('renders all four zones with the new default layout and disabled reset button', async () => {
    const { root } = await renderAppearance()
    const headerZone = root.querySelector('[data-zone="header"]') as HTMLElement
    const mainZone = root.querySelector('[data-zone="main"]') as HTMLElement
    const moreZone = root.querySelector('[data-zone="more"]') as HTMLElement
    const hiddenZone = root.querySelector('[data-zone="hidden"]') as HTMLElement

    expect(Array.from(headerZone.querySelectorAll('[data-sidebar-item]')).map((el) => el.getAttribute('data-sidebar-item'))).toEqual([
      'now',
      'inbox',
    ])
    expect(Array.from(mainZone.querySelectorAll('[data-sidebar-item]')).map((el) => el.getAttribute('data-sidebar-item'))).toEqual([
      'unread',
      'starred',
      'drafts',
      'sent',
      'contacts',
    ])
    expect(Array.from(moreZone.querySelectorAll('[data-sidebar-item]')).map((el) => el.getAttribute('data-sidebar-item'))).toEqual([
      'archived',
      'junk',
      'trash',
    ])
    expect(hiddenZone.querySelectorAll('[data-sidebar-item]')).toHaveLength(0)
    expect(within(root).getByRole('button', { name: '恢复默认' })).toBeDisabled()
  })

  it('supports pinning, tucking into more, hiding, reordering across zones, and resetting to default', async () => {
    const client = createMockClient()
    const spy = vi.spyOn(client, 'updateSettings')
    const { root } = await renderAppearance(client)

    // Inbox cannot be moved to More or Hidden, only Fixed at top / Main list.
    const inboxRow = root.querySelector('[data-sidebar-item="inbox"]') as HTMLElement
    expect(within(inboxRow).queryByRole('button', { name: '将收件箱移至更多' })).not.toBeInTheDocument()
    expect(within(inboxRow).queryByRole('button', { name: '隐藏收件箱' })).not.toBeInTheDocument()

    // Fix Junk directly at top (header) -> addresses #747.
    await userEvent.click(within(root).getByRole('button', { name: '将垃圾邮件固定到顶部' }))
    await waitFor(() => expect(spy).toHaveBeenLastCalledWith({
      layout: {
        sidebar: {
          header: ['now', 'inbox', 'junk'],
          main: ['unread', 'starred', 'drafts', 'sent', 'contacts'],
          more: ['archived', 'trash'],
          hidden: [],
        },
      },
    }))

    // Hide Now -> addresses #762.
    await userEvent.click(within(root).getByRole('button', { name: '隐藏此刻' }))
    await waitFor(() => expect(spy).toHaveBeenLastCalledWith({
      layout: {
        sidebar: {
          header: ['inbox', 'junk'],
          main: ['unread', 'starred', 'drafts', 'sent', 'contacts'],
          more: ['archived', 'trash'],
          hidden: ['now'],
        },
      },
    }))

    // Move Drafts into More.
    await userEvent.click(within(root).getByRole('button', { name: '将草稿移至更多' }))
    await waitFor(() => expect(spy).toHaveBeenLastCalledWith({
      layout: {
        sidebar: {
          header: ['inbox', 'junk'],
          main: ['unread', 'starred', 'sent', 'contacts'],
          more: ['archived', 'trash', 'drafts'],
          hidden: ['now'],
        },
      },
    }))

    // Move Unread up across the boundary from Main into Header.
    await userEvent.click(within(root).getByRole('button', { name: '上移未读' }))
    await waitFor(() => expect(spy).toHaveBeenLastCalledWith({
      layout: {
        sidebar: {
          header: ['inbox', 'junk', 'unread'],
          main: ['starred', 'sent', 'contacts'],
          more: ['archived', 'trash', 'drafts'],
          hidden: ['now'],
        },
      },
    }))

    // Reset restores empty canonical arrays.
    const reset = within(root).getByRole('button', { name: '恢复默认' })
    expect(reset).toBeEnabled()
    await userEvent.click(reset)
    await waitFor(() => expect(spy).toHaveBeenLastCalledWith({
      layout: {
        sidebar: { header: [], main: [], more: [], hidden: [] },
      },
    }))
    await waitFor(() => expect(within(root).getByRole('button', { name: '恢复默认' })).toBeDisabled())
  })
})
