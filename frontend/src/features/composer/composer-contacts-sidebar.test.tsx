import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { ContactDirectoryProvider } from '@/features/contacts/contact-directory'
import type { CollectedContact, Contact, ContactGroup, Draft } from '@/generated/accounts'
import { Composer } from './composer'
import { COMPOSER_CONTACTS_OPEN_KEY, COMPOSER_CONTACTS_TAB_KEY, ComposerContactsSidebar } from './composer-contacts-sidebar'

const dndCallbacks = vi.hoisted(() => ({
  onDragStart: null as ((event: { operation: { source?: { data?: unknown } } }) => void) | null,
  onDragEnd: null as ((event: { canceled: boolean; operation: { source?: { data?: unknown }; target?: { data?: unknown } } }) => void) | null,
}))

vi.mock('@dnd-kit/react', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@dnd-kit/react')>()
  return {
    ...actual,
    DragDropProvider: (props: Parameters<typeof actual.DragDropProvider>[0]) => {
      dndCallbacks.onDragStart = (props.onDragStart as typeof dndCallbacks.onDragStart) ?? null
      dndCallbacks.onDragEnd = (props.onDragEnd as typeof dndCallbacks.onDragEnd) ?? null
      return <actual.DragDropProvider {...props} />
    },
  }
})

vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown> }) {
      useImperativeHandle(editorRef, () => ({
        focus: () => undefined,
        getSelection: () => null,
        setSelection: () => undefined,
        insertInlineImages: vi.fn(),
        dropTargetAt: vi.fn(() => null),
      }), [])
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const account = exampleAccount({ senderName: '林薇', emailAddress: 'work@example.com' })

function makeDraft(overrides: Partial<Draft> = {}): Draft {
  return {
    id: DRAFT_ID,
    accountId: account.id,
    senderAddress: null,
    kind: 'new',
    origin: 'user',
    sourceEmailId: null,
    to: [],
    cc: [],
    bcc: [],
    subject: '',
    bodyText: '',
    bodyHtml: '',
    inReplyTo: null,
    references: null,
    templateId: null,
    untouchedFingerprint: null,
    createdAt: '2026-12-23T00:00:00Z',
    updatedAt: '2026-12-23T00:00:00Z',
    revision: 1,
    attachments: [],
    ...overrides,
  }
}

const savedContacts: Contact[] = [
  {
    id: 'c-zhang',
    bookId: 'local-default',
    displayName: '张三',
    emails: [
      { address: 'zhangsan@acme.com', label: '工作', isPrimary: true },
      { address: 'zs.home@example.org', label: '个人', isPrimary: false },
    ],
    company: '星火科技',
    title: '产品经理',
    phone: '',
    notes: '',
    isStarred: true,
    source: 'manual',
    groupIds: ['g-eng'],
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  },
  {
    id: 'c-li',
    bookId: 'local-default',
    displayName: '李四',
    emails: [{ address: 'lisi@acme.com', label: '', isPrimary: true }],
    company: '星火科技',
    title: '研发',
    phone: '',
    notes: '',
    isStarred: false,
    source: 'manual',
    groupIds: ['g-eng'],
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  },
  {
    id: 'c-wang',
    bookId: 'local-default',
    displayName: '王五',
    emails: [{ address: 'wangwu@acme.com', label: '', isPrimary: true }],
    company: '',
    title: '',
    phone: '',
    notes: '',
    isStarred: false,
    source: 'manual',
    groupIds: [],
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  },
]

const contactGroups: ContactGroup[] = [
  {
    id: 'g-eng',
    bookId: 'local-default',
    name: '研发组',
    sortOrder: 0,
    memberCount: 2,
    memberContactIds: ['c-zhang', 'c-li'],
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  },
]

const collectedContacts: CollectedContact[] = [
  {
    address: 'zhao@partner.io',
    name: '赵六',
    sentCount: 5,
    receivedCount: 3,
    lastInteractionAt: '2026-12-20T00:00:00Z',
  },
  // Duplicate of saved contact — should be deduplicated out of collected section.
  {
    address: 'zhangsan@acme.com',
    name: '张三旧名',
    sentCount: 10,
    receivedCount: 10,
    lastInteractionAt: '2026-12-22T00:00:00Z',
  },
  // Own account address — should be excluded from collected section.
  {
    address: 'work@example.com',
    name: '我自己',
    sentCount: 20,
    receivedCount: 0,
    lastInteractionAt: '2026-12-23T00:00:00Z',
  },
]

function setup(initial: Draft = makeDraft()) {
  const client = testClient([account])
  client.listContacts.mockResolvedValue(savedContacts)
  client.listContactGroups.mockResolvedValue(contactGroups)
  client.listCollectedContacts.mockResolvedValue(collectedContacts)
  let current = initial
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = {
      ...current,
      to: request.to,
      cc: request.cc,
      bcc: request.bcc,
      subject: request.subject,
      bodyHtml: request.bodyHtml,
      bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''),
      revision: current.revision + 1,
    }
    return structuredClone(current)
  })
  const view = render(
    <ContactDirectoryProvider client={client}>
      <Toaster />
      <Composer
        client={client}
        draftId={DRAFT_ID}
        accounts={[account]}
        onSent={vi.fn()}
        onDiscarded={vi.fn()}
      />
    </ContactDirectoryProvider>,
  )
  return { client, view }
}

const headerRows = () => document.querySelector('[data-slot="composer-header-rows"]') as HTMLElement

afterEach(() => {
  localStorage.clear()
  dndCallbacks.onDragStart = null
  dndCallbacks.onDragEnd = null
})

describe('composer contacts sidebar', () => {
  it('toggles open/closed and remembers the last state across remounts', async () => {
    const first = setup()
    await screen.findByRole('textbox', { name: '正文' })
    expect(screen.queryByRole('complementary', { name: '联系人' })).not.toBeInTheDocument()

    const toggle = screen.getByRole('button', { name: '联系人侧栏' })
    expect(toggle).toHaveAttribute('aria-pressed', 'false')
    await userEvent.click(toggle)
    expect(toggle).toHaveAttribute('aria-pressed', 'true')
    expect(await screen.findByRole('complementary', { name: '联系人' })).toBeInTheDocument()
    expect(localStorage.getItem(COMPOSER_CONTACTS_OPEN_KEY)).toBe('1')

    first.view.unmount()

    // Remounting opens the sidebar automatically because it remembered the last state.
    setup()
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })
    expect(sidebar).toBeInTheDocument()

    await userEvent.click(within(sidebar).getByRole('button', { name: '关闭联系人侧栏' }))
    expect(screen.queryByRole('complementary', { name: '联系人' })).not.toBeInTheDocument()
    expect(localStorage.getItem(COMPOSER_CONTACTS_OPEN_KEY)).toBeNull()
  })

  it('shows saved multi-email contacts and deduplicated collected correspondents, filtering by Pinyin initials', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    localStorage.setItem(COMPOSER_CONTACTS_TAB_KEY, 'all')
    setup()
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })

    expect(await within(sidebar).findByText('zhangsan@acme.com · 工作')).toBeInTheDocument()
    expect(within(sidebar).getByText('zs.home@example.org · 个人')).toBeInTheDocument()
    expect(await within(sidebar).findByText('赵六')).toBeInTheDocument()
    // Duplicate saved email and own mailbox address must not appear in collected contacts.
    expect(within(sidebar).queryByText('张三旧名')).not.toBeInTheDocument()
    expect(within(sidebar).queryByText('work@example.com')).not.toBeInTheDocument()

    const search = within(sidebar).getByRole('textbox', { name: '搜索姓名、拼音或邮箱' })
    await userEvent.type(search, 'zl')
    expect(within(sidebar).getByText('赵六')).toBeInTheDocument()
    expect(within(sidebar).queryByText('李四')).not.toBeInTheDocument()

    // Pressing Escape clears non-empty search without closing the docked sidebar.
    await userEvent.keyboard('{Escape}')
    expect(search).toHaveValue('')
    expect(screen.getByRole('complementary', { name: '联系人' })).toBeInTheDocument()
    expect(within(sidebar).getByText('李四')).toBeInTheDocument()
  })

  it('supports switching target row to Cc, rapid click-to-add, status badges, toggle removal, and preserves typed text', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    localStorage.setItem(COMPOSER_CONTACTS_TAB_KEY, 'all')
    setup()
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })
    await within(sidebar).findByText('李四')

    // Click the Cc radio in the sidebar: opens Cc row on the left and keeps it visible.
    await userEvent.click(within(sidebar).getByRole('radio', { name: '抄送' }))
    const ccInput = screen.getByRole('combobox', { name: '抄送' })
    expect(ccInput).toBeInTheDocument()

    // Type an uncommitted address in Cc before clicking a contact in the sidebar.
    await userEvent.type(ccInput, 'typed@example.com')

    await userEvent.click(within(sidebar).getByRole('button', { name: /李四/ }))
    await userEvent.click(within(sidebar).getByRole('button', { name: /王五/ }))

    const ccField = ccInput.closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(ccField).getByRole('button', { name: 'typed@example.com' })).toBeInTheDocument()
    expect(within(ccField).getByRole('button', { name: '李四' })).toBeInTheDocument()
    expect(within(ccField).getByRole('button', { name: '王五' })).toBeInTheDocument()

    // Sidebar marks both contacts with Cc badge.
    const liRow = within(sidebar).getByRole('button', { name: /李四/ })
    expect(liRow).toHaveAttribute('data-assigned-row', 'cc')
    expect(within(liRow).getByText('抄送')).toBeInTheDocument()

    // Clicking an already-Cc contact again toggles it out of Cc.
    await userEvent.click(liRow)
    expect(within(ccField).queryByRole('button', { name: '李四' })).not.toBeInTheDocument()
    expect(liRow).not.toHaveAttribute('data-assigned-row')
  })

  it('keeps target row synced with focused recipient field and prevents header collapse while open', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    setup(makeDraft({ to: [{ name: '王五', address: 'wangwu@acme.com' }] }))
    const body = await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })

    // Focus body: header stays expanded while the contacts sidebar is open.
    act(() => body.focus())
    expect(headerRows()).not.toHaveAttribute('data-collapsed')

    // Click Cc button on the To row -> focuses Cc and syncs sidebar target radio to Cc.
    await userEvent.click(screen.getByRole('button', { name: '抄送' }))
    expect(within(sidebar).getByRole('radio', { name: '抄送' })).toHaveAttribute('aria-checked', 'true')
  })

  it('adds whole groups via click or drag-and-drop without duplicating recipients already in To', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    setup(makeDraft({ to: [{ name: '张三', address: 'zhangsan@acme.com' }] }))
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })

    // Switch to Groups tab and inspect group row.
    await userEvent.click(within(sidebar).getByRole('tab', { name: '分组' }))
    expect(await within(sidebar).findByText('研发组')).toBeInTheDocument()

    // Drag the whole group onto the collapsed Cc row toggle.
    act(() => {
      const payload = {
        kind: 'sidebar-recipients',
        label: '研发组（2 人）',
        isGroup: true,
        recipients: [
          { name: '张三', address: 'zhangsan@acme.com', valid: true },
          { name: '李四', address: 'lisi@acme.com', valid: true },
        ],
      }
      dndCallbacks.onDragStart?.({ operation: { source: { data: payload } } })
      dndCallbacks.onDragEnd?.({
        canceled: false,
        operation: {
          source: { data: payload },
          target: { data: { row: 'cc' } },
        },
      })
    })

    // Cc opens with only 李四 (张三 stays in To without duplication).
    const ccField = (await screen.findByRole('combobox', { name: '抄送' })).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(ccField).getByRole('button', { name: '李四' })).toBeInTheDocument()
    expect(within(ccField).queryByRole('button', { name: '张三' })).not.toBeInTheDocument()

    // Drag a single contact already in To onto Bcc -> moves them from To to Bcc cleanly.
    act(() => {
      const payload = {
        kind: 'sidebar-recipients',
        label: '张三',
        recipients: [{ name: '张三', address: 'zhangsan@acme.com', valid: true }],
      }
      dndCallbacks.onDragStart?.({ operation: { source: { data: payload } } })
      dndCallbacks.onDragEnd?.({
        canceled: false,
        operation: {
          source: { data: payload },
          target: { data: { row: 'bcc' } },
        },
      })
    })

    const toField = screen.getByRole('combobox', { name: '收件人' }).closest('[data-slot="recipient-field"]') as HTMLElement
    const bccField = (await screen.findByRole('combobox', { name: '密送' })).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(toField).queryByRole('button', { name: '张三' })).not.toBeInTheDocument()
    expect(within(bccField).getByRole('button', { name: '张三' })).toBeInTheDocument()
  })

  it('expands a group inline to show and pick individual members', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    setup()
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })

    await userEvent.click(within(sidebar).getByRole('tab', { name: '分组' }))
    await within(sidebar).findByText('研发组')
    await userEvent.click(within(sidebar).getByRole('button', { name: '展开分组 研发组' }))

    expect(within(sidebar).getByText('zhangsan@acme.com')).toBeInTheDocument()
    await userEvent.click(within(sidebar).getByRole('button', { name: /张三/ }))

    const toField = screen.getByRole('combobox', { name: '收件人' }).closest('[data-slot="recipient-field"]') as HTMLElement
    await waitFor(() => expect(within(toField).getByRole('button', { name: '张三' })).toBeInTheDocument())
  })

  it('folds empty Cc cleanly when dragging its sole contact away and ignores no-op same-row drops', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    localStorage.setItem(COMPOSER_CONTACTS_TAB_KEY, 'all')
    const { client } = setup(makeDraft({ cc: [{ name: '李四', address: 'lisi@acme.com' }] }))
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })
    await within(sidebar).findByText('李四')

    // Target Cc, then drop 李四 back onto Cc -> no-op (no draft mutation).
    await userEvent.click(within(sidebar).getByRole('radio', { name: '抄送' }))
    const callsBefore = client.updateDraft.mock.calls.length
    act(() => {
      const payload = {
        kind: 'sidebar-recipients',
        label: '李四',
        recipients: [{ name: '李四', address: 'lisi@acme.com', valid: true }],
      }
      dndCallbacks.onDragEnd?.({
        canceled: false,
        operation: { source: { data: payload }, target: { data: { row: 'cc' } } },
      })
    })
    expect(client.updateDraft.mock.calls.length).toBe(callsBefore)

    // Drag the sole Cc contact from sidebar to To -> moves to To and folds empty Cc.
    act(() => {
      const payload = {
        kind: 'sidebar-recipients',
        label: '李四',
        recipients: [{ name: '李四', address: 'lisi@acme.com', valid: true }],
      }
      dndCallbacks.onDragEnd?.({
        canceled: false,
        operation: { source: { data: payload }, target: { data: { row: 'to' } } },
      })
    })

    const toField = screen.getByRole('combobox', { name: '收件人' }).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(toField).getByRole('button', { name: '李四' })).toBeInTheDocument()
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()
  })

  it('disables sidebar interactions when the draft is locked in the send queue', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    localStorage.setItem(COMPOSER_CONTACTS_TAB_KEY, 'all')
    const { client } = setup()
    const body = await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })
    await within(sidebar).findByText('李四')

    client.onDrafts.mock.calls[0]?.[0]?.({ draftId: DRAFT_ID, accountId: account.id, change: 'locked' })
    await waitFor(() => expect(body).toBeDisabled())

    expect(within(sidebar).getByRole('radio', { name: '抄送' })).toBeDisabled()
    expect(within(sidebar).getByRole('button', { name: /李四/ })).toBeDisabled()
  })

  it('handles overlay mode Escape safely across IME composition, send confirmation, and search clear', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 560 })
    try {
      setup(makeDraft({ to: [{ name: '张三', address: 'zhangsan@acme.com' }], subject: '测试' }))
      await screen.findByRole('textbox', { name: '正文' })
      const sidebar = await screen.findByRole('complementary', { name: '联系人' })
      expect(sidebar).toHaveAttribute('data-mode', 'overlay')

      const search = within(sidebar).getByRole('textbox', { name: '搜索姓名、拼音或邮箱' })
      await userEvent.type(search, 'zs')

      // First Escape inside non-empty search clears search without closing overlay.
      fireEvent.keyDown(search, { key: 'Escape' })
      expect(search).toHaveValue('')
      expect(screen.getByRole('complementary', { name: '联系人' })).toBeInTheDocument()

      // Escape during IME composition must not close overlay.
      fireEvent.keyDown(search, { key: 'Escape', isComposing: true })
      expect(screen.getByRole('complementary', { name: '联系人' })).toBeInTheDocument()

      // Enter send confirmation stage: Escape cancels confirmation first without closing overlay.
      await userEvent.click(screen.getByRole('button', { name: '发送' }))
      await waitFor(() => expect(screen.getByRole('button', { name: '确认发送' })).toHaveAttribute('data-stage', 'confirm'))
      fireEvent.keyDown(window, { key: 'Escape' })
      await waitFor(() => expect(screen.getByRole('button', { name: '发送' })).toHaveAttribute('data-stage', 'idle'))
      expect(screen.getByRole('complementary', { name: '联系人' })).toBeInTheDocument()

      // Next Escape on empty search closes the overlay drawer.
      fireEvent.keyDown(search, { key: 'Escape' })
      await waitFor(() => expect(screen.queryByRole('complementary', { name: '联系人' })).not.toBeInTheDocument())
    } finally {
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth
    }
  })

  it('isolates sidebar render crashes inside FailureBoundary so composing remains usable', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    try {
      const client = testClient([account])
      const brokenContact = {
        ...savedContacts[0],
        get emails(): Contact['emails'] {
          throw new Error('corrupt contact payload')
        },
      }
      client.listContacts.mockResolvedValue([brokenContact])
      client.listContactGroups.mockResolvedValue([])
      client.listCollectedContacts.mockResolvedValue([])
      client.getDraft.mockResolvedValue(makeDraft())

      render(
        <>
          <Toaster />
          <Composer
            client={client}
            draftId={DRAFT_ID}
            accounts={[account]}
            onSent={vi.fn()}
            onDiscarded={vi.fn()}
          />
        </>,
      )

      const subject = await screen.findByRole('textbox', { name: '主题' })
      await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('contactCard'))
      expect(screen.queryByRole('complementary', { name: '联系人' })).not.toBeInTheDocument()
      await userEvent.type(subject, '正常写信')
      expect(subject).toHaveValue('正常写信')
    } finally {
      consoleError.mockRestore()
    }
  })

  it('defers collected/group queries until draft loads and shows skeleton placeholders while loading', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    localStorage.setItem(COMPOSER_CONTACTS_TAB_KEY, 'all')
    let resolveDraft!: (draft: Draft) => void
    let resolveCollected!: (items: CollectedContact[]) => void
    const client = testClient([account])
    client.getDraft.mockImplementation(() => new Promise((resolve) => { resolveDraft = resolve }))
    client.listContacts.mockResolvedValue(savedContacts)
    client.listContactGroups.mockResolvedValue(contactGroups)
    client.listCollectedContacts.mockImplementation(() => new Promise((resolve) => { resolveCollected = resolve }))

    render(
      <ContactDirectoryProvider client={client}>
        <Toaster />
        <Composer
          client={client}
          draftId={DRAFT_ID}
          accounts={[account]}
          onSent={vi.fn()}
          onDiscarded={vi.fn()}
        />
      </ContactDirectoryProvider>,
    )

    // While the draft is still loading, heavy sidebar queries must not fire yet.
    expect(screen.getByLabelText('正在打开草稿')).toBeInTheDocument()
    expect(client.listCollectedContacts).not.toHaveBeenCalled()
    expect(client.listContactGroups).not.toHaveBeenCalled()

    // Once the draft resolves, saved contacts render immediately while collected contacts show skeleton rows.
    act(() => resolveDraft(makeDraft()))
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })
    expect(await within(sidebar).findByText('zhangsan@acme.com · 工作')).toBeInTheDocument()
    expect(within(sidebar).getByRole('status', { name: '正在加载联系人' })).toBeInTheDocument()
    await waitFor(() => expect(client.listCollectedContacts).toHaveBeenCalledTimes(1))
    // Inactive Groups tab stays lazy until selected.
    expect(client.listContactGroups).not.toHaveBeenCalled()
    expect(within(sidebar).getByRole('status', { name: '正在加载联系人' })).toBeInTheDocument()

    // Resolving collected contacts replaces the skeleton with real rows.
    act(() => resolveCollected(collectedContacts))
    expect(await within(sidebar).findByText('赵六')).toBeInTheDocument()
    expect(within(sidebar).queryByRole('status', { name: '正在加载联系人' })).not.toBeInTheDocument()

    // Switching to Groups lazily triggers listContactGroups.
    await userEvent.click(within(sidebar).getByRole('tab', { name: '分组' }))
    await waitFor(() => expect(client.listContactGroups).toHaveBeenCalledTimes(1))
    expect(await within(sidebar).findByText('研发组')).toBeInTheDocument()
  })

  it('defers recent query by a macrotask after sidebar mount while showing skeletons', async () => {
    const client = testClient([account])
    client.listContacts.mockResolvedValue(savedContacts)
    client.listContactGroups.mockResolvedValue(contactGroups)
    client.listCollectedContacts.mockResolvedValue(collectedContacts)

    render(
      <ContactDirectoryProvider client={client}>
        <ComposerContactsSidebar
          client={client}
          mode="docked"
          targetRow="to"
          onTargetRowChange={vi.fn()}
          rowByAddress={new Map()}
          ownAddresses={new Set(['work@example.com'])}
          onToggleRecipient={vi.fn()}
          onAddGroup={vi.fn()}
          onClose={vi.fn()}
        />
      </ContactDirectoryProvider>,
    )

    const sidebar = screen.getByRole('complementary', { name: '联系人' })
    expect(within(sidebar).getByRole('tab', { name: '最近' })).toHaveAttribute('aria-selected', 'true')
    // Immediately after mount (before the macrotask timer fires), heavy queries have not started yet.
    expect(client.listCollectedContacts).not.toHaveBeenCalled()
    expect(client.listContactGroups).not.toHaveBeenCalled()
    expect(within(sidebar).getByRole('status', { name: '正在加载联系人' })).toBeInTheDocument()

    // Once the macrotask fires, only the active Recent tab query runs with includeSaved + sort: 'recent'.
    await waitFor(() => expect(client.listCollectedContacts).toHaveBeenCalledWith({
      limit: 30,
      includeSaved: true,
      sort: 'recent',
    }))
    expect(client.listContactGroups).not.toHaveBeenCalled()
    expect(await within(sidebar).findByText('赵六')).toBeInTheDocument()
    expect(within(sidebar).queryByRole('status', { name: '正在加载联系人' })).not.toBeInTheDocument()
  })

  it('defaults to Recent tab, ranks by lastSentAt then lastReceivedAt, enriches saved contacts, supports Pinyin search/click, and remembers tab choice', async () => {
    localStorage.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    const recentFixtures: CollectedContact[] = [
      // Received-only with newest overall timestamp -> must still rank AFTER sent contacts.
      {
        address: 'inbound@partner.io',
        name: '周七',
        sentCount: 0,
        receivedCount: 4,
        lastInteractionAt: '2026-12-25T10:00:00Z',
        lastReceivedAt: '2026-12-25T10:00:00Z',
      },
      // Unsaved correspondent with older lastSentAt -> ranks #2.
      {
        address: 'zhao@partner.io',
        name: '赵六',
        sentCount: 8,
        receivedCount: 2,
        lastInteractionAt: '2026-12-20T09:00:00Z',
        lastSentAt: '2026-12-20T09:00:00Z',
        lastReceivedAt: '2026-12-19T09:00:00Z',
      },
      // Saved contact with newest lastSentAt -> ranks #1 and inherits saved displayName + emailLabel.
      {
        address: 'zhangsan@acme.com',
        name: '张三旧名',
        sentCount: 1,
        receivedCount: 1,
        lastInteractionAt: '2026-12-24T08:00:00Z',
        lastSentAt: '2026-12-24T08:00:00Z',
        lastReceivedAt: '2026-12-23T08:00:00Z',
      },
      // Own address -> excluded.
      {
        address: 'work@example.com',
        name: '我自己',
        sentCount: 5,
        receivedCount: 0,
        lastInteractionAt: '2026-12-25T11:00:00Z',
        lastSentAt: '2026-12-25T11:00:00Z',
      },
    ]
    const first = setup()
    first.client.listCollectedContacts.mockResolvedValue(recentFixtures)
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar = await screen.findByRole('complementary', { name: '联系人' })

    expect(within(sidebar).getByRole('tab', { name: '最近' })).toHaveAttribute('aria-selected', 'true')
    await within(sidebar).findByText('zhangsan@acme.com · 工作')

    // Order: 张三 (saved, newest lastSentAt) -> 赵六 (older lastSentAt) -> 周七 (received-only).
    const rows = Array.from(sidebar.querySelectorAll<HTMLButtonElement>('[data-slot="sidebar-contact-row"]'))
    expect(rows.map((row) => row.textContent)).toEqual([
      expect.stringContaining('张三'),
      expect.stringContaining('赵六'),
      expect.stringContaining('周七'),
    ])
    expect(within(sidebar).queryByText('张三旧名')).not.toBeInTheDocument()
    expect(within(sidebar).queryByText('work@example.com')).not.toBeInTheDocument()

    // Pinyin search filters recent contacts (including saved company/name metadata).
    const search = within(sidebar).getByRole('textbox', { name: '搜索姓名、拼音或邮箱' })
    await userEvent.type(search, 'zq')
    expect(within(sidebar).getByText('周七')).toBeInTheDocument()
    expect(within(sidebar).queryByText('赵六')).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')

    // Clicking a recent contact adds it to To and displays the assigned badge.
    await userEvent.click(within(sidebar).getByRole('button', { name: /周七/ }))
    const toField = screen.getByRole('combobox', { name: '收件人' }).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(toField).getByRole('button', { name: '周七' })).toBeInTheDocument()

    // Switching to People persists tab preference across remounts.
    await userEvent.click(within(sidebar).getByRole('tab', { name: '联系人' }))
    expect(localStorage.getItem(COMPOSER_CONTACTS_TAB_KEY)).toBe('all')
    first.view.unmount()

    const second = setup()
    second.client.listCollectedContacts.mockResolvedValue(recentFixtures)
    await screen.findByRole('textbox', { name: '正文' })
    const sidebar2 = await screen.findByRole('complementary', { name: '联系人' })
    expect(within(sidebar2).getByRole('tab', { name: '联系人' })).toHaveAttribute('aria-selected', 'true')
  })
})
