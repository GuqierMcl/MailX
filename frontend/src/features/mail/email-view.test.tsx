import { act, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { EmailDetail, Folder } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { EmailView } from './email-view'
import { DEFAULT_MAIL_SETTINGS } from './mail-defaults'
import { i18n } from '@/i18n'

function setup() {
  render(
    <TooltipProvider>
      <EmailView
        client={testClient()} email={null} loading error={null} downloading={false}
        onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()}
      />
    </TooltipProvider>,
  )
}

async function focus(name: string) {
  const target = screen.getByRole('button', { name })
  // Keyboard focus is how a disabled button's tooltip is reached (its wrapper takes the tab stop).
  for (let i = 0; i < 40; i++) {
    await userEvent.tab()
    if (document.activeElement === target || document.activeElement?.contains(target)) return
  }
  throw new Error(`could not focus ${name}`)
}

describe('reader toolbar tooltips', () => {
  it('updates actions that were previously module-level labels when the language changes', async () => {
    setup()
    await act(async () => { await i18n.changeLanguage('en') })
    expect(screen.getByRole('toolbar', { name: 'Message actions' })).toBeInTheDocument()
    for (const name of ['Archive', 'Reply', 'Reply all', 'Forward', 'Mark as unread', 'Add star', 'Close message']) {
      expect(screen.getByRole('button', { name })).toBeInTheDocument()
    }
    expect(screen.queryByRole('button', { name: '回复' })).not.toBeInTheDocument()
  })

  it('uses tooltips, not native titles, and names every icon button', () => {
    setup()
    const bar = screen.getByRole('toolbar', { name: '邮件操作' })
    expect(bar.querySelectorAll('[title]')).toHaveLength(0)
    for (const name of ['归档', '回复', '全部回复', '转发', '标为未读', '加星标', '关闭邮件']) {
      expect(screen.getByRole('button', { name })).toBeInTheDocument()
    }
  })

  it('shows the Esc shortcut on the close button', async () => {
    setup()
    await focus('关闭邮件')
    expect(await screen.findByText('关闭邮件（Esc）')).toBeInTheDocument()
  })
})

describe('message location', () => {
  it.each([
    ['drafts', 'Drafts', '草稿'],
    ['archive', 'Archive', '归档'],
    ['other', 'Archive', 'Archive'],
  ] as const)('names a %s folder called %s like the sidebar does', async (role, name, label) => {
    const account = exampleAccount({ displayName: '工作邮箱' })
    const folder: Folder = {
      id: 'folder', accountId: account.id, parentId: null, name, role, selectable: true, countsKnown: true,
      unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }
    const email: EmailDetail = {
      summary: {
        senderGroup: null,
        id: 'located-mail', accountId: account.id, folderId: folder.id, subject: 'Located',
        from: { name: null, address: 'synthetic@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: false, bodyState: 'failed', previewState: 'failed', offlineState: 'headersOnly', preview: '',
      },
      to: [{ name: '收件人', address: 'reader@example.com' }], cc: [], replyTo: [], attachments: [], receivedAs: null, body: null, bodyFailure: 'corrupt',
    }
    render(<TooltipProvider><EmailView client={testClient([account])} email={email} accounts={[account]} folders={[folder]} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    await userEvent.click(screen.getByTitle('收件人'))
    expect(await screen.findByText(`工作邮箱 · ${label}`)).toBeInTheDocument()
  })
})

describe('body failure guidance', () => {
  it.each([
    ['providerPolicy', 'netease163', /阻止了正文下载/],
    ['providerPolicy', 'netease126', /阻止了正文下载/],
    ['providerPolicy', 'neteaseYeah', /阻止了正文下载/],
    ['providerPolicy', null, /阻止了正文下载/],
    ['authentication', 'netease163', /邮箱登录失败/],
  ] as const)('explains %s for %s and retries only when the reader asks', async (bodyFailure, providerId, expectedHint) => {
    const account = exampleAccount({ providerId })
    const email: EmailDetail = {
      summary: {
        senderGroup: null,
        id: 'policy-mail', accountId: account.id, folderId: 'inbox', subject: 'Policy failure',
        from: { name: null, address: 'synthetic@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: false, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: false, bodyState: 'failed', previewState: 'failed', offlineState: 'headersOnly', preview: '',
      },
      to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, body: null, bodyFailure,
    }
    const onDownload = vi.fn()
    const client = testClient([account])
    render(<TooltipProvider><EmailView client={client} email={email} providerId={providerId} loading={false} error={null} downloading={false}
      onDownload={onDownload} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(screen.getByRole('alert')).toHaveTextContent(expectedHint)
    if (bodyFailure === 'providerPolicy') expect(screen.queryByText(/邮箱登录失败/)).not.toBeInTheDocument()
    expect(onDownload).not.toHaveBeenCalled()
    if (bodyFailure === 'providerPolicy' && providerId) {
      await userEvent.click(screen.getByRole('button', { name: '查看官方帮助' }))
      expect(client.openProviderHelp).toHaveBeenCalledWith(providerId)
    } else {
      expect(screen.queryByRole('button', { name: '查看官方帮助' })).not.toBeInTheDocument()
      expect(client.openProviderHelp).not.toHaveBeenCalled()
    }
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(onDownload).toHaveBeenCalledOnce()
  })

  it('hides retry for permanent corrupt / bodyUnavailable messages', () => {
    const account = exampleAccount()
    const email: EmailDetail = {
      summary: {
        senderGroup: null,
        id: 'corrupt-mail', accountId: account.id, folderId: 'inbox', subject: 'Corrupt local copy',
        from: { name: null, address: 'synthetic@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: false, bodyState: 'failed', previewState: 'failed', offlineState: 'bodyUnavailable', preview: '',
      },
      to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, body: null, bodyFailure: 'corrupt',
    }
    render(<TooltipProvider><EmailView client={testClient([account])} email={email} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(screen.getByRole('alert')).toHaveTextContent(/已损坏或丢失/)
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('explains parse failure distinctly from connection errors and allows manual retry on remote-linked mail', async () => {
    const account = exampleAccount()
    const email: EmailDetail = {
      summary: {
        senderGroup: null,
        id: 'parse-mail', accountId: account.id, folderId: 'inbox', subject: 'Malformed MIME',
        from: { name: null, address: 'synthetic@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: false, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: false, bodyState: 'failed', previewState: 'failed', offlineState: 'headersOnly', preview: '',
      },
      to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, body: null, bodyFailure: 'parse',
    }
    const onDownload = vi.fn()
    render(<TooltipProvider><EmailView client={testClient([account])} email={email} providerId={null} loading={false} error={null} downloading={false}
      onDownload={onDownload} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(screen.getByRole('alert')).toHaveTextContent(/格式异常，无法解析正文/)
    expect(onDownload).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(onDownload).toHaveBeenCalledOnce()
  })
})

describe('local-only sent copy', () => {
  function localEmail(localOnly: boolean): EmailDetail {
    return {
      summary: {
        senderGroup: null,
        id: localOnly ? 'local-sent:1' : 'sent-1', accountId: 'a', folderId: 'sent', subject: 'Sent copy',
        from: { name: null, address: 'me@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [{ name: null, address: 'you@example.com' }], total: 1 }, localOnly, archived: false,
        hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
      },
      to: [{ name: null, address: 'you@example.com' }], cc: [], replyTo: [], attachments: [], body: { kind: 'text', text: 'hi' } as never, receivedAs: null, bodyFailure: null,
    }
  }
  function mount(email: EmailDetail, extra: { onRemoveLocal?: (e: EmailDetail['summary']) => void, onRespond?: () => void } = {}) {
    render(<TooltipProvider><EmailView client={testClient([exampleAccount()])} email={email} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={extra.onRespond ?? vi.fn()} onRemoveLocal={extra.onRemoveLocal} /></TooltipProvider>)
  }

  it('hides read and star actions, shows the marker, keeps reply actions', () => {
    mount(localEmail(true), { onRemoveLocal: vi.fn() })
    expect(screen.queryByRole('button', { name: /标为(已读|未读)/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /星标/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '删除' })).not.toBeInTheDocument()
    expect(screen.getByRole('img', { name: '仅在本机' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
  })

  it('keeps flag actions and no marker for a server message', () => {
    mount(localEmail(false), { onRemoveLocal: vi.fn() })
    expect(screen.getByRole('button', { name: /标为未读/ })).toBeInTheDocument()
    expect(screen.queryByRole('img', { name: '仅在本机' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '从本机移除' })).not.toBeInTheDocument()
  })

  it('removes only after the confirm dialog is accepted', async () => {
    const onRemoveLocal = vi.fn()
    mount(localEmail(true), { onRemoveLocal })
    await userEvent.click(screen.getByRole('button', { name: '从本机移除' }))
    expect(await screen.findByText(/不影响服务器，且无法撤销/)).toBeInTheDocument()
    expect(onRemoveLocal).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(onRemoveLocal).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '从本机移除' }))
    await userEvent.click(await screen.findByRole('button', { name: '移除' }))
    expect(onRemoveLocal).toHaveBeenCalledWith(expect.objectContaining({ id: 'local-sent:1' }))
  })
})

describe('bottom quick reply bar', () => {
  function detail(): EmailDetail {
    return {
      summary: {
        senderGroup: null,
        id: 'quick-mail', accountId: 'a', folderId: 'inbox', subject: 'Quick reply',
        from: { name: null, address: 'lin@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null,
        to: { addresses: [{ name: null, address: 'you@example.com' }], total: 2 }, localOnly: false, archived: false,
        hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
      },
      to: [{ name: null, address: 'you@example.com' }, { name: null, address: 'boss@example.com' }], cc: [], replyTo: [], attachments: [],
      body: { kind: 'text', text: 'hi' } as never, receivedAs: null, bodyFailure: null,
    }
  }

  it('shows by default and disappears once the setting is turned off', async () => {
    const client = testClient([exampleAccount()])
    const view = () => (
      <TooltipProvider>
        <EmailView client={client} email={detail()} providerId={null} loading={false} error={null} downloading={false}
          onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} />
      </TooltipProvider>
    )

    const first = render(view())
    await waitFor(() => expect(client.getSettings).toHaveBeenCalled())
    expect(await screen.findByRole('button', { name: '回复此邮件' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '全部回复此邮件' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '转发此邮件' })).toBeInTheDocument()
    first.unmount()

    await client.updateSettings({ mail: { ...DEFAULT_MAIL_SETTINGS, quickReplyBar: false } })
    render(view())
    await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(2))
    expect(screen.queryByRole('button', { name: '回复此邮件' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '全部回复此邮件' })).not.toBeInTheDocument()
  })
})

describe('local archive button', () => {
  function detail(archived: boolean, folderId = 'inbox'): EmailDetail {
    return {
      summary: {
        senderGroup: null,
        id: 'mail-1', accountId: 'a', folderId, subject: 'Hi',
        from: { name: null, address: 'lin@example.com' }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived,
        hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
      },
      to: [], cc: [], replyTo: [], attachments: [], body: { kind: 'text', text: 'hi' } as never, receivedAs: null, bodyFailure: null,
    }
  }
  function mount(email: EmailDetail, onArchive?: () => void) {
    render(<TooltipProvider><EmailView client={testClient([exampleAccount()])} email={email} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} onArchive={onArchive} /></TooltipProvider>)
  }

  it('archives an inbox message', async () => {
    const onArchive = vi.fn()
    mount(detail(false), onArchive)
    await userEvent.click(screen.getByRole('button', { name: '归档' }))
    expect(onArchive).toHaveBeenCalledWith(expect.objectContaining({ id: 'mail-1' }), true)
  })

  it('moves an archived message back to the inbox', async () => {
    const onArchive = vi.fn()
    mount(detail(true), onArchive)
    expect(screen.queryByRole('button', { name: '归档' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '移回收件箱' }))
    expect(onArchive).toHaveBeenCalledWith(expect.objectContaining({ id: 'mail-1' }), false)
  })

  it('is disabled with an explanation outside the inbox', async () => {
    mount(detail(false, 'trash'))
    expect(screen.getByRole('button', { name: '归档' })).toBeDisabled()
    await focus('归档')
    expect(await screen.findByText('只有收件箱中的邮件可以归档')).toBeInTheDocument()
  })
})

describe('Edit as New entry points', () => {
  const folder = (id: string, role: Folder['role']): Folder => ({
    id, accountId: 'a', parentId: null, name: id, role, selectable: true, countsKnown: true,
    unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
  })
  const folders = [folder('inbox', 'inbox'), folder('sent', 'sent')]
  function email(folderId: string, from = 'other@example.com', localOnly = false): EmailDetail {
    return {
      summary: {
        senderGroup: null,
        id: localOnly ? 'local-sent:1' : 'mail-1', accountId: 'a', folderId, subject: 'Weekly report',
        from: { name: null, address: from }, receivedAt: '2026-10-28T00:00:00Z',
        isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null,
        to: { addresses: [{ name: null, address: 'you@example.com' }], total: 1 }, localOnly, archived: false,
        hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
      },
      to: [{ name: null, address: 'you@example.com' }], cc: [], replyTo: [], attachments: [],
      body: { kind: 'text', text: 'hi' } as never, receivedAs: null, bodyFailure: null,
    }
  }
  function mount(detail: EmailDetail, options: { onRespond?: (kind: string, intent?: unknown) => void; isOwnSender?: (email: EmailDetail['summary']) => boolean } = {}) {
    render(<TooltipProvider><EmailView client={testClient([exampleAccount()])} email={detail} folders={folders} isOwnSender={options.isOwnSender} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={options.onRespond ?? vi.fn()} /></TooltipProvider>)
  }

  it('offers Edit as New in the card bar and toolbar for sent-folder mail', async () => {
    const onRespond = vi.fn()
    mount(email('sent'), { onRespond })
    const pills = screen.getAllByRole('button', { name: '再次编辑' })
    expect(pills.length).toBeGreaterThanOrEqual(2)
    await userEvent.click(pills[0])
    expect(onRespond).toHaveBeenCalledWith('editAsNew', undefined)
  })

  it('keeps Edit as New out of the card bar for received mail and inside the toolbar more menu', async () => {
    const onRespond = vi.fn()
    mount(email('inbox'), { onRespond })
    expect(screen.queryByRole('button', { name: '再次编辑' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '再次编辑' }))
    expect(onRespond).toHaveBeenCalledWith('editAsNew', undefined)
  })

  it('treats mail from one of the account own addresses as sent-like', () => {
    mount(email('inbox', 'me@example.com'), { isOwnSender: () => true })
    expect(screen.getAllByRole('button', { name: '再次编辑' }).length).toBeGreaterThanOrEqual(2)
  })
})
