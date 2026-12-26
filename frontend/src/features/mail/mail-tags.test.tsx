import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import type { EmailDetail, EmailSummary, MailTag } from '@/generated/accounts'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { TooltipProvider } from '@/components/ui/tooltip'
import { testClient } from '@/features/accounts/test-fixtures'
import { TagsPane } from '@/features/settings/tags-pane'
import { EmailView } from './email-view'
import { EmailRowTags, ReaderTagChips } from './tag-badge'
import { TagDialog } from './tag-dialog'
import { TagPickerBody } from './tag-picker'
import { tagCheckState } from './tag-utils'
import { toSelected } from './use-list-selection'
import { MailSidebar } from './mail-sidebar'
import { MailRail } from './mail-rail'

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

describe('EmailRowTags', () => {
  const tags = [
    makeTag({ id: 't1', name: '待回复', color: '#d97706', sortOrder: 0 }),
    makeTag({ id: 't2', name: '财务', color: '#2563eb', sortOrder: 1 }),
    makeTag({ id: 't3', name: '重要项目', color: '#7c3aed', sortOrder: 2 }),
  ]
  const tagsById = new Map(tags.map((tag) => [tag.id, tag]))

  it('renders nothing when untagged', () => {
    const { container } = render(
      <TooltipProvider>
        <EmailRowTags tagIds={[]} tagsById={tagsById} />
      </TooltipProvider>,
    )
    expect(container.querySelector('[data-slot="email-row-tags"]')).toBeNull()
  })

  it('renders at most one micro-pill and +N overflow badge', () => {
    const { container } = render(
      <TooltipProvider>
        <EmailRowTags tagIds={['t1', 't2', 't3']} tagsById={tagsById} />
      </TooltipProvider>,
    )
    expect(container.querySelectorAll('[data-slot="email-row-tag-pill"]')).toHaveLength(1)
    expect(screen.getByText('待回复')).toBeTruthy()
    expect(screen.getByText('+2')).toBeTruthy()
    expect(screen.queryByText('财务')).toBeNull()
  })

  it('hides the active tag inside its own tag view', () => {
    const { rerender, container } = render(
      <TooltipProvider>
        <EmailRowTags tagIds={['t1', 't2']} tagsById={tagsById} activeTagId="t1" />
      </TooltipProvider>,
    )
    expect(screen.queryByText('待回复')).toBeNull()
    expect(screen.getByText('财务')).toBeTruthy()
    expect(container.querySelector('[data-slot="email-row-tag-overflow"]')).toBeNull()

    rerender(
      <TooltipProvider>
        <EmailRowTags tagIds={['t1']} tagsById={tagsById} activeTagId="t1" />
      </TooltipProvider>,
    )
    expect(container.querySelector('[data-slot="email-row-tags"]')).toBeNull()
  })

  it('renders up to 4 dots plus +N overflow in dotOnly mode and renders nothing in hidden mode', () => {
    const fiveTags = [
      ...tags,
      makeTag({ id: 't4', name: '法务', color: '#16a34a', sortOrder: 3 }),
      makeTag({ id: 't5', name: '出行', color: '#dc2626', sortOrder: 4 }),
    ]
    const fiveMap = new Map(fiveTags.map((tag) => [tag.id, tag]))

    const { container, rerender } = render(
      <TooltipProvider>
        <EmailRowTags tagIds={['t1', 't2', 't3', 't4', 't5']} tagsById={fiveMap} style="dotOnly" />
      </TooltipProvider>,
    )
    expect(container.querySelector('[data-slot="email-row-tags"]')?.getAttribute('data-style')).toBe('dotOnly')
    expect(container.querySelector('[data-slot="email-row-tags"]')?.getAttribute('aria-label')).toBe('待回复 · 财务 · 重要项目 · 法务 · 出行')
    expect(container.querySelectorAll('.mail-tag-dot')).toHaveLength(4)
    expect(screen.getByText('+1')).toBeTruthy()
    expect(screen.queryByText('待回复')).toBeNull()

    rerender(
      <TooltipProvider>
        <EmailRowTags tagIds={['t1', 't2']} tagsById={fiveMap} style="hidden" />
      </TooltipProvider>,
    )
    expect(container.querySelector('[data-slot="email-row-tags"]')).toBeNull()
  })
})

describe('TagDialog custom color', () => {
  it('supports picking a custom hex color alongside presets', async () => {
    const onSubmit = vi.fn(async () => undefined)
    const onClose = vi.fn()
    render(
      <TagDialog
        open
        title="新建标签"
        submitLabel="创建"
        onClose={onClose}
        onSubmit={onSubmit}
      />,
    )
    const nameInput = screen.getByLabelText('标签名称')
    fireEvent.change(nameInput, { target: { value: '自定义色标签' } })
    const colorInput = document.querySelector<HTMLInputElement>('input[type="color"]')!
    expect(colorInput).toBeTruthy()
    fireEvent.input(colorInput, { target: { value: '#12ab34' } })
    fireEvent.click(screen.getByRole('button', { name: '创建' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({ name: '自定义色标签', color: '#12ab34' }))
  })
})

describe('ReaderTagChips', () => {
  const tags = [
    makeTag({ id: 't1', name: '待回复', color: '#d97706' }),
    makeTag({ id: 't2', name: '法务', color: '#16a34a' }),
  ]
  const tagsById = new Map(tags.map((tag) => [tag.id, tag]))

  it('renders nothing when untagged', () => {
    const { container } = render(<ReaderTagChips tagIds={[]} tagsById={tagsById} />)
    expect(container.firstChild).toBeNull()
  })

  it('renders clickable chips and supports removing a tag', () => {
    const onSelectTag = vi.fn()
    const onRemoveTag = vi.fn()
    render(
      <ReaderTagChips
        tagIds={['t1', 't2']}
        tagsById={tagsById}
        onSelectTag={onSelectTag}
        onRemoveTag={onRemoveTag}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '待回复' }))
    expect(onSelectTag).toHaveBeenCalledWith('t1')

    fireEvent.click(screen.getByRole('button', { name: '移除标签 法务' }))
    expect(onRemoveTag).toHaveBeenCalledWith('t2')
  })
})

describe('TagPickerBody', () => {
  it('computes tri-state check states across multiple targets', () => {
    expect(tagCheckState('t1', [{ id: 'e1', tagIds: ['t1'] }, { id: 'e2', tagIds: ['t1', 't2'] }])).toBe('checked')
    expect(tagCheckState('t2', [{ id: 'e1', tagIds: ['t1'] }, { id: 'e2', tagIds: ['t1', 't2'] }])).toBe('indeterminate')
    expect(tagCheckState('t3', [{ id: 'e1', tagIds: ['t1'] }, { id: 'e2', tagIds: ['t1', 't2'] }])).toBe('unchecked')
  })

  it('offers three one-click starter presets when no tags exist yet', async () => {
    const onToggleTag = vi.fn(async () => undefined)
    const onCreateAndApply = vi.fn(async () => undefined)
    render(
      <TagPickerBody
        tags={[]}
        targets={[{ id: 'e1', tagIds: [] }]}
        onToggleTag={onToggleTag}
        onCreateAndApply={onCreateAndApply}
      />,
    )
    const starter = screen.getByRole('button', { name: '待回复' })
    expect(screen.getByRole('button', { name: '待处理' })).toBeTruthy()
    expect(screen.getByRole('button', { name: '需关注' })).toBeTruthy()

    fireEvent.click(starter)
    await waitFor(() => expect(onCreateAndApply).toHaveBeenCalledWith('待回复', '#d97706'))
  })

  it('creates and applies a new tag on Enter when search has no exact match', async () => {
    const onToggleTag = vi.fn(async () => undefined)
    const onCreateAndApply = vi.fn(async () => undefined)
    render(
      <TagPickerBody
        tags={[makeTag({ id: 't1', name: '财务', color: '#2563eb' })]}
        targets={[{ id: 'e1', tagIds: [] }]}
        onToggleTag={onToggleTag}
        onCreateAndApply={onCreateAndApply}
      />,
    )
    const input = screen.getByPlaceholderText('搜索或新建标签…')
    fireEvent.change(input, { target: { value: '合同审批' } })
    fireEvent.keyDown(input, { key: 'Enter' })

    await waitFor(() => expect(onCreateAndApply).toHaveBeenCalledWith('合同审批', '#16a34a'))
  })
})

describe('Sidebar & Rail tags visibility', () => {
  const baseProps = {
    accounts: [],
    folders: [],
    syncStates: {},
    mailbox: { kind: 'unified', role: 'inbox' } as const,
    onSelect: vi.fn(),
    onOpenAccounts: vi.fn(),
    onOpenSettings: vi.fn(),
    onCompose: vi.fn(),
    onRefresh: vi.fn(async () => undefined),
    draftCount: 0,
    outboxCount: 0,
  }

  it('shows a lightweight Tags section when zero tags exist, hides it when hideTagsSection is enabled, and renders dual-weight counts once tags exist', () => {
    const onSelect = vi.fn()
    const onCreateTag = vi.fn(async (request: { name: string; color: string }) => makeTag({ id: 't-new', name: request.name, color: request.color }))
    const { rerender, container } = render(
      <TooltipProvider>
        <MailSidebar {...baseProps} loading={false} onSelect={onSelect} onCreateTag={onCreateTag} tags={[]} />
      </TooltipProvider>,
    )
    expect(screen.getByText('标签')).toBeTruthy()

    rerender(
      <TooltipProvider>
        <MailSidebar
          {...baseProps}
          loading={false}
          onSelect={onSelect}
          onCreateTag={onCreateTag}
          tags={[]}
          sidebar={{ header: [], main: [], more: [], hidden: [], hideTagsSection: true }}
        />
      </TooltipProvider>,
    )
    expect(screen.queryByText('标签')).toBeNull()

    const tags = [
      makeTag({ id: 't1', name: '待回复', color: '#d97706', unreadCount: 3, totalCount: 5 }),
      makeTag({ id: 't2', name: '已完成', color: '#16a34a', unreadCount: 0, totalCount: 4 }),
      makeTag({ id: 't3', name: '空白', color: '#2563eb', unreadCount: 0, totalCount: 0 }),
    ]
    rerender(
      <TooltipProvider>
        <MailSidebar {...baseProps} loading={false} onSelect={onSelect} onCreateTag={onCreateTag} tags={tags} />
      </TooltipProvider>,
    )
    expect(screen.getByText('标签')).toBeTruthy()
    const badges = container.querySelectorAll('[data-slot="tag-count-badge"]')
    expect(badges).toHaveLength(2)
    expect(badges[0].textContent).toBe('3/ 5')
    expect(badges[1].textContent).toBe('4')
    fireEvent.click(screen.getByRole('button', { name: /待回复/ }))
    expect(onSelect).toHaveBeenCalledWith({ kind: 'tag', tagId: 't1' })
  })

  it('renders the collapsed rail Tags button only when at least one tag exists', () => {
    const { rerender } = render(
      <TooltipProvider>
        <MailRail {...baseProps} tags={[]} />
      </TooltipProvider>,
    )
    expect(screen.queryByRole('button', { name: '标签' })).toBeNull()

    rerender(
      <TooltipProvider>
        <MailRail
          {...baseProps}
          tags={[makeTag({ id: 't1', name: '待回复', color: '#d97706', unreadCount: 1, totalCount: 2 })]}
        />
      </TooltipProvider>,
    )
    expect(screen.getByRole('button', { name: '标签' })).toBeTruthy()

    rerender(
      <TooltipProvider>
        <MailRail
          {...baseProps}
          sidebar={{ header: [], main: [], more: [], hidden: [], hideTagsSection: true }}
          tags={[makeTag({ id: 't1', name: '待回复', color: '#d97706', unreadCount: 1, totalCount: 2 })]}
        />
      </TooltipProvider>,
    )
    expect(screen.queryByRole('button', { name: '标签' })).toBeNull()
  })

  it('opens the collapsed rail Tags dropdown cleanly, marks the active tag, and selects another tag', async () => {
    const user = userEvent.setup()
    const onSelect = vi.fn()
    const tags = [
      makeTag({ id: 't1', name: '待回复', color: '#d97706', unreadCount: 3, totalCount: 5 }),
      makeTag({ id: 't2', name: '已完成', color: '#16a34a', unreadCount: 0, totalCount: 4 }),
    ]

    render(
      <TooltipProvider>
        <MailRail
          {...baseProps}
          mailbox={{ kind: 'tag', tagId: 't1' }}
          onSelect={onSelect}
          tags={tags}
        />
      </TooltipProvider>,
    )

    await user.click(screen.getByRole('button', { name: '标签' }))

    const group = await screen.findByRole('group', { name: '标签' })
    expect(group).toBeTruthy()

    const activeItem = screen.getByRole('menuitem', { name: /待回复/ })
    expect(activeItem.getAttribute('aria-current')).toBe('page')
    expect(activeItem.textContent).toContain('3')

    const secondItem = screen.getByRole('menuitem', { name: /已完成/ })
    expect(secondItem.getAttribute('aria-current')).toBeNull()

    await user.click(secondItem)
    expect(onSelect).toHaveBeenCalledWith({ kind: 'tag', tagId: 't2' })
  })

  it('does not crash when menu or select labels are rendered outside an explicit Group', async () => {
    const user = userEvent.setup()

    render(
      <div>
        <DropdownMenu>
          <DropdownMenuTrigger render={<button type="button">打开下拉</button>} />
          <DropdownMenuContent>
            <DropdownMenuLabel>独立分组标题</DropdownMenuLabel>
            <DropdownMenuItem>下拉项</DropdownMenuItem>
            <DropdownMenuRadioGroup value="r1">
              <DropdownMenuLabel>单选分组标题</DropdownMenuLabel>
              <DropdownMenuRadioItem value="r1">单选项</DropdownMenuRadioItem>
            </DropdownMenuRadioGroup>
          </DropdownMenuContent>
        </DropdownMenu>

        <ContextMenu>
          <ContextMenuTrigger>右键区域</ContextMenuTrigger>
          <ContextMenuContent>
            <ContextMenuLabel>独立右键标题</ContextMenuLabel>
            <ContextMenuItem>右键项</ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>

        <Select defaultValue="a">
          <SelectTrigger aria-label="独立选择">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectLabel>独立选项标题</SelectLabel>
            <SelectItem value="a">选项 A</SelectItem>
          </SelectContent>
        </Select>
      </div>,
    )

    await user.click(screen.getByRole('button', { name: '打开下拉' }))
    expect(await screen.findByText('独立分组标题')).toBeTruthy()
    const radioGroup = screen.getByRole('group', { name: '单选分组标题' })
    expect(radioGroup.getAttribute('data-slot')).toBe('dropdown-menu-radio-group')
    await user.keyboard('{Escape}')

    fireEvent.contextMenu(screen.getByText('右键区域'))
    expect(await screen.findByText('独立右键标题')).toBeTruthy()
    await user.keyboard('{Escape}')

    await user.click(screen.getByRole('combobox', { name: '独立选择' }))
    expect(await screen.findByText('独立选项标题')).toBeTruthy()
  })
})

describe('TagsPane', () => {
  it('renders starter presets when empty and reorders tags with up/down controls', async () => {
    const client = testClient()
    let stored: MailTag[] = []
    client.listMailTags.mockImplementation(async () => stored)
    client.createMailTag.mockImplementation(async (request) => {
      const created = makeTag({ id: `tag-${stored.length + 1}`, name: request.name, color: request.color, sortOrder: stored.length })
      stored = [...stored, created]
      return created
    })
    client.reorderMailTags.mockImplementation(async (ids) => {
      const byId = new Map(stored.map((item) => [item.id, item]))
      stored = ids.map((id, index) => ({ ...byId.get(id)!, sortOrder: index }))
      return stored
    })

    const { unmount } = render(<TagsPane client={client} />)
    await screen.findByText('还没有创建任何标签。')
    fireEvent.click(screen.getByRole('button', { name: '待回复' }))
    await waitFor(() => expect(client.createMailTag).toHaveBeenCalledWith({ name: '待回复', color: '#d97706' }))
    unmount()

    stored = [
      makeTag({ id: 't1', name: '待回复', color: '#d97706', sortOrder: 0, totalCount: 2 }),
      makeTag({ id: 't2', name: '财务', color: '#2563eb', sortOrder: 1, totalCount: 1 }),
    ]
    render(<TagsPane client={client} />)
    await screen.findByText('财务')
    fireEvent.click(screen.getByRole('button', { name: '将「财务」上移' }))
    await waitFor(() => expect(client.reorderMailTags).toHaveBeenCalledWith(['t2', 't1']))
  })
})

describe('Selection & Reading-First tag isolation', () => {
  it('preserves tagIds when converting listed rows to SelectedEmail for multi-select tri-state', () => {
    const row: EmailSummary = {
      id: 'm1',
      accountId: 'acc-1',
      folderId: 'inbox',
      subject: 'Tagged mail',
      from: { name: 'Alice', address: 'alice@example.test' },
      to: { addresses: [], total: 0 },
      preview: 'hello',
      receivedAt: '2026-10-20T00:00:00Z',
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      pendingChanges: false,
      matchSnippet: null,
      localOnly: false,
      archived: false,
      senderGroup: null,
      tagIds: ['t1', 't2'],
    }
    expect(toSelected(row).tagIds).toEqual(['t1', 't2'])
  })

  it('keeps message subject and sender readable if tag chip rendering fails', () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    try {
      const client = testClient()
      const brokenTagsMap = {
        size: 1,
        get: () => {
          throw new Error('corrupted tag catalog')
        },
      } as unknown as ReadonlyMap<string, MailTag>
      const detail: EmailDetail = {
        summary: {
          id: 'm-readable',
          accountId: 'acc-1',
          folderId: 'inbox',
          subject: '重要合同确认',
          from: { name: 'Alice', address: 'alice@example.test' },
          to: { addresses: [{ name: 'Me', address: 'me@example.test' }], total: 1 },
          preview: '正文内容',
          receivedAt: '2026-10-20T00:00:00Z',
          isRead: true,
          isStarred: false,
          hasAttachment: false,
          bodyState: 'ready',
          previewState: 'ready',
          offlineState: 'offlineReady',
          pendingChanges: false,
          matchSnippet: null,
          localOnly: false,
          archived: false,
          senderGroup: null,
          tagIds: ['t1'],
        },
        to: [{ name: 'Me', address: 'me@example.test' }],
        cc: [],
        replyTo: [],
        receivedAs: null,
        body: { text: '合同详情正文', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
        bodyFailure: null,
        attachments: [],
      }

      render(
        <TooltipProvider>
          <EmailView
            client={client}
            email={detail}
            loading={false}
            error={null}
            downloading={false}
            onDownload={vi.fn()}
            onFlag={vi.fn()}
            onClose={vi.fn()}
            onRespond={vi.fn()}
            tagsById={brokenTagsMap}
          />
        </TooltipProvider>,
      )

      expect(screen.getByRole('heading', { name: '重要合同确认' })).toBeTruthy()
      expect(screen.getByText('合同详情正文')).toBeTruthy()
    } finally {
      consoleError.mockRestore()
    }
  })
})
