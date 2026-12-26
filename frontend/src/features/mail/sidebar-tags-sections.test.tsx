import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, within } from '@/test/render'
import type { Folder, MailTag, SidebarSettings } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount } from '@/features/accounts/test-fixtures'
import { MailSidebar } from './mail-sidebar'

function makeTag(overrides: Partial<MailTag> & Pick<MailTag, 'id' | 'name' | 'color'>): MailTag {
  return {
    sortOrder: 0,
    unreadCount: 0,
    totalCount: 0,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    ...overrides,
  }
}

function makeFolder(overrides: Partial<Folder> & Pick<Folder, 'id' | 'accountId' | 'name'>): Folder {
  return {
    parentId: null,
    role: 'other',
    origin: 'remote',
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0,
    archivedCount: 0,
    archivedUnreadCount: 0,
    ...overrides,
  }
}

const BASE_PROPS = {
  syncStates: {},
  mailbox: { kind: 'unified', role: 'inbox' } as const,
  loading: false,
  onSelect: vi.fn(),
  onOpenAccounts: vi.fn(),
  onOpenSettings: vi.fn(),
  onCompose: vi.fn(),
  onRefresh: vi.fn(async () => undefined),
  draftCount: 0,
  outboxCount: 0,
}

describe('Sidebar collapsible sections, pinned tags, and multi-account pinned folders', () => {
  it('collapses a section to show unread summary pill and persists collapsedSections', async () => {
    const user = userEvent.setup()
    const onUpdateSidebar = vi.fn()
    const tags = [
      makeTag({ id: '00000000-0000-4000-8000-000000000001', name: '待回复', color: '#d97706', unreadCount: 2, totalCount: 14 }),
      makeTag({ id: '00000000-0000-4000-8000-000000000002', name: '财务', color: '#2563eb', unreadCount: 0, totalCount: 3 }),
    ]

    const { rerender, container } = render(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[]}
          folders={[]}
          tags={tags}
          onUpdateSidebar={onUpdateSidebar}
        />
      </TooltipProvider>,
    )

    const tagsGroup = container.querySelector('[data-slot="sidebar-tags-group"]')!
    expect(within(tagsGroup as HTMLElement).getByText('待回复')).toBeTruthy()
    expect(within(tagsGroup as HTMLElement).queryByText('2')).toBeTruthy()

    await user.click(within(tagsGroup as HTMLElement).getByRole('button', { name: '标签' }))
    expect(onUpdateSidebar).toHaveBeenCalledWith(expect.objectContaining({
      collapsedSections: ['tags'],
    }))

    rerender(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[]}
          folders={[]}
          tags={tags}
          sidebar={{ header: [], main: [], more: [], hidden: [], collapsedSections: ['tags'] }}
          onUpdateSidebar={onUpdateSidebar}
        />
      </TooltipProvider>,
    )
    const collapsedGroup = container.querySelector('[data-slot="sidebar-tags-group"]')!
    const unreadPill = collapsedGroup.querySelector('[data-slot="section-collapsed-unread"]')
    expect(unreadPill?.textContent).toBe('2')
  })

  it('reorders lower sections and hides the Tags section from header context menu', async () => {
    const user = userEvent.setup()
    const onUpdateSidebar = vi.fn()
    const acc = exampleAccount({ id: 'acc-1', displayName: '工作邮箱' })
    const tags = [makeTag({ id: '00000000-0000-4000-8000-000000000001', name: '待回复', color: '#d97706' })]

    const { container } = render(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[acc]}
          folders={[makeFolder({ id: 'f-1', accountId: acc.id, name: '项目', pinnedPosition: 0 })]}
          tags={tags}
          onUpdateSidebar={onUpdateSidebar}
        />
      </TooltipProvider>,
    )

    const tagsGroup = container.querySelector('[data-slot="sidebar-tags-group"]')!
    fireEvent.contextMenu(within(tagsGroup as HTMLElement).getByRole('button', { name: '标签' }))
    await user.click(await screen.findByRole('menuitem', { name: '上移分组' }))
    expect(onUpdateSidebar).toHaveBeenCalledWith(expect.objectContaining({
      sections: ['tags', 'pinned', 'mailboxes', 'localFolders'],
    }))

    onUpdateSidebar.mockClear()
    fireEvent.contextMenu(within(tagsGroup as HTMLElement).getByRole('button', { name: '标签' }))
    await user.click(await screen.findByRole('menuitem', { name: '隐藏「标签」分组' }))
    expect(onUpdateSidebar).toHaveBeenCalledWith(expect.objectContaining({
      hideTagsSection: true,
    }))
  })

  it('renders pinned folders with inline muted account suffix only when multiple accounts exist, and pins tags without account suffix', async () => {
    const user = userEvent.setup()
    const onUpdateSidebar = vi.fn()
    const acc1 = exampleAccount({ id: 'acc-1', displayName: '工作邮箱', color: '#2563eb' })
    const acc2 = exampleAccount({ id: 'acc-2', displayName: '个人邮箱', emailAddress: 'me@example.org', color: '#16a34a' })
    const pinnedFolder = makeFolder({ id: 'f-proj', accountId: acc1.id, name: '项目', pinnedPosition: 0, unreadCount: 1 })
    const tagId = '00000000-0000-4000-8000-000000000001'
    const tag = makeTag({ id: tagId, name: '重要', color: '#d97706', unreadCount: 2, totalCount: 8 })
    const sidebarWithPinnedTag: SidebarSettings = {
      header: [],
      main: [],
      more: [],
      hidden: [],
      pinnedTagIds: [tagId],
      pinnedOrder: ['folder:f-proj', `tag:${tagId}`],
    }

    const { rerender, container } = render(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[acc1, acc2]}
          folders={[pinnedFolder]}
          tags={[tag]}
          sidebar={sidebarWithPinnedTag}
          onUpdateSidebar={onUpdateSidebar}
        />
      </TooltipProvider>,
    )

    const pinnedGroup = container.querySelector('[data-slot="sidebar-pinned-group"]')!
    const accountSuffix = pinnedGroup.querySelector('[data-slot="pinned-folder-account"]')
    expect(accountSuffix?.textContent).toContain('工作邮箱')

    const pinnedTag = pinnedGroup.querySelector('[data-slot="pinned-tag-item"]')!
    expect(pinnedTag).toBeTruthy()
    expect(pinnedTag.textContent).toContain('重要')
    expect(pinnedTag.querySelector('[data-slot="pinned-folder-account"]')).toBeNull()
    expect(pinnedTag.querySelector('[data-slot="tag-count-badge"]')?.textContent).toBe('2/ 8')

    // Single account: omit the redundant account suffix on pinned folders.
    rerender(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[acc1]}
          folders={[pinnedFolder]}
          tags={[tag]}
          sidebar={sidebarWithPinnedTag}
          onUpdateSidebar={onUpdateSidebar}
        />
      </TooltipProvider>,
    )
    const singleAccountPinnedGroup = container.querySelector('[data-slot="sidebar-pinned-group"]')!
    expect(singleAccountPinnedGroup.querySelector('[data-slot="pinned-folder-account"]')).toBeNull()

    // Unpin tag via context menu on the tag row.
    const tagsGroup = container.querySelector('[data-slot="sidebar-tags-group"]')!
    fireEvent.contextMenu(within(tagsGroup as HTMLElement).getByRole('button', { name: /重要/ }))
    await user.click(await screen.findByRole('menuitem', { name: '取消置顶' }))
    expect(onUpdateSidebar).toHaveBeenCalledWith(expect.objectContaining({
      pinnedOrder: ['folder:f-proj'],
    }))
  })

  it('temporarily reveals a collapsed section when selection jumps into it', () => {
    const tagId = '00000000-0000-4000-8000-000000000001'
    const tag = makeTag({ id: tagId, name: '待回复', color: '#d97706', unreadCount: 1, totalCount: 3 })
    const collapsedSidebar: SidebarSettings = {
      header: [],
      main: [],
      more: [],
      hidden: [],
      collapsedSections: ['tags'],
    }
    const { rerender, container } = render(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          accounts={[]}
          folders={[]}
          tags={[tag]}
          sidebar={collapsedSidebar}
          onUpdateSidebar={vi.fn()}
        />
      </TooltipProvider>,
    )
    expect(container.querySelector('[data-slot="sidebar-tags-group"] [data-slot="section-collapsed-unread"]')).toBeTruthy()

    rerender(
      <TooltipProvider>
        <MailSidebar
          {...BASE_PROPS}
          mailbox={{ kind: 'tag', tagId }}
          accounts={[]}
          folders={[]}
          tags={[tag]}
          sidebar={collapsedSidebar}
          onUpdateSidebar={vi.fn()}
        />
      </TooltipProvider>,
    )
    const tagsGroup = container.querySelector('[data-slot="sidebar-tags-group"]')!
    expect(tagsGroup.querySelector('[data-slot="section-collapsed-unread"]')).toBeNull()
    expect(within(tagsGroup as HTMLElement).getByRole('button', { name: /待回复/ })).toBeTruthy()
  })
})
