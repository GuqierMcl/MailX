import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { act, render, screen, waitFor, within } from '@/test/render'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft, EmailDetail, EmailSummary, ToolActivity } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { categoryKeys, createQueryClient, mailKeys } from '@/lib/query-client'
import { i18n } from '@/i18n'
import { ChatEnvContext, type ChatEnv } from './chat-env'
import { ChatMessages } from './chat-messages'
import type { ChatMessage, ChatTurn } from './chat-model'
import type { RunTool } from './use-assistant-run'
import { toolLabel, UNDO_WINDOW_MS } from './tool-labels'
import { ToolRow } from './tool-parts'

const account = exampleAccount({ displayName: '工作邮箱' })
const summary = (id: string, over: Partial<EmailSummary> = {}): EmailSummary => ({
  senderGroup: null, id, accountId: account.id, folderId: 'inbox', subject: `邮件 ${id}`, from: { name: '王五', address: 'wang@example.com' }, preview: '',
  receivedAt: '2026-11-16T08:00:00Z', isRead: false, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
  to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...over,
})
const detail = (id: string): EmailDetail => ({ summary: summary(id), to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] })

const tool = (over: Partial<ToolActivity> & { settledAt?: number | null; at?: number }): RunTool => ({
  callId: 'k1', name: 'mail_archive', status: 'done', summary: { type: 'done' }, at: 0, settledAt: Date.now(), ...over,
})

function setup(env: Partial<ChatEnv> = {}) {
  const client = testClient([account])
  const handlers = {
    onOpenEmail: vi.fn(),
    onOpenDraft: vi.fn(),
    respond: vi.fn(),
    retry: vi.fn(),
    newChat: vi.fn(),
    openSettings: vi.fn(),
    focusInput: vi.fn(),
    markUndone: vi.fn(),
    regenerate: vi.fn(),
    continueReply: vi.fn(),
    onEdit: vi.fn(),
  }
  const value: ChatEnv = { client, accounts: [], folders: [], onOpenFolder: vi.fn(), undone: new Set(), ...handlers, ...env }
  const view = (children: React.ReactNode) => <TooltipProvider><ChatEnvContext value={value}>{children}</ChatEnvContext></TooltipProvider>
  return { client, ...handlers, view }
}

afterEach(() => { vi.useRealTimers() })

describe('ToolRow', () => {
  it.each([
    ['mail_conversation', '正在查看往来邮件…', '找到了 3 封往来邮件'],
    ['mail_contacts', '正在查找联系人…', '找到了 3 位联系人'],
  ])('describes %s with its found count', (name, running, done) => {
    const { view } = setup()
    const { rerender } = render(view(<ToolRow tool={tool({ name, status: 'running', summary: { type: 'pending' } })} />))
    expect(screen.getByText(running)).toBeInTheDocument()
    rerender(view(<ToolRow tool={tool({ name, summary: { type: 'found', count: 3 } })} />))
    expect(screen.getByText(done)).toBeInTheDocument()
    expect(screen.queryByText('完成了一步')).not.toBeInTheDocument()
  })

  it.each([
    ['mail_conversation', 'Found 1 email in the conversation', 'Found 2 emails in the conversation'],
    ['mail_contacts', 'Found 1 contact', 'Found 2 contacts'],
  ])('uses English singular and plural counts for %s', async (name, singular, plural) => {
    await i18n.changeLanguage('en')
    try {
      expect(toolLabel(tool({ name, summary: { type: 'found', count: 1 } }))).toBe(singular)
      expect(toolLabel(tool({ name, summary: { type: 'found', count: 2 } }))).toBe(plural)
    } finally {
      await i18n.changeLanguage('zh-CN')
    }
  })

  it('says what it is doing, then what it did, without raw tool names', () => {
    const { view } = setup()
    const { rerender } = render(view(<ToolRow tool={tool({ name: 'mail_search', status: 'running', summary: { type: 'pending' } })} />))
    expect(screen.getByText('正在搜索邮件…')).toBeInTheDocument()
    rerender(view(<ToolRow tool={tool({ name: 'mail_search', summary: { type: 'found', count: 12 } })} />))
    expect(screen.getByText('搜索了 12 封邮件')).toBeInTheDocument()
    expect(screen.queryByText(/mail_search/)).not.toBeInTheDocument()
    rerender(view(<ToolRow tool={tool({ name: 'mystery_tool', summary: { type: 'done' } })} />))
    expect(screen.getByText('完成了一步')).toBeInTheDocument()
    rerender(view(<ToolRow tool={tool({ name: 'mail_search', status: 'failed', summary: { type: 'error', code: 'x' } })} />))
    expect(screen.getByText('这一步没有成功')).toBeInTheDocument()
  })

  it('expands a read step to the emails it touched and opens one', async () => {
    const { client, view, onOpenEmail } = setup()
    client.getEmail.mockImplementation(async (id) => detail(id))
    render(view(<ToolRow tool={tool({ name: 'mail_read', summary: { type: 'read', emailIds: ['m1'] } })} />))
    expect(screen.getByText('阅读了 1 封邮件')).toBeInTheDocument()
    expect(client.getEmail).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '展开详情' }))
    const chip = await screen.findByRole('button', { name: /王五 · 邮件 m1/ })
    await userEvent.click(chip)
    expect(onOpenEmail).toHaveBeenCalledWith({ id: 'm1', accountId: account.id })
  })

  it('undoes an archive with the token from the step, once', async () => {
    const { client, view, markUndone } = setup()
    render(view(<ToolRow tool={tool({ summary: { type: 'changed', count: 3, emailIds: [], undo: { type: 'archive', token: 'tok-1' } } })} />))
    expect(screen.getByText('归档了 3 封')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(client.undoArchive).toHaveBeenCalledWith('tok-1')
    await waitFor(() => expect(markUndone).toHaveBeenCalledWith('k1'))
  })

  it('writes flags back to their old values, grouped', async () => {
    const { client, view } = setup()
    render(view(<ToolRow tool={tool({
      name: 'mail_flags',
      summary: {
        type: 'changed', count: 3, emailIds: [],
        undo: { type: 'flags', restore: [
          { emailId: 'a', isRead: false, isStarred: null }, { emailId: 'b', isRead: false, isStarred: true }, { emailId: 'c', isRead: true, isStarred: null },
        ] },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(client.setFlags).toHaveBeenCalledTimes(3))
    expect(client.setFlags).toHaveBeenCalledWith(['a', 'b'], 'read', false)
    expect(client.setFlags).toHaveBeenCalledWith(['c'], 'read', true)
    expect(client.setFlags).toHaveBeenCalledWith(['b'], 'starred', true)
  })

  it('shows 已撤销 after the undo, and drops the button when the host no longer has it', async () => {
    const { client, view } = setup({ undone: new Set(['k1']) })
    const { rerender } = render(view(<ToolRow tool={tool({ summary: { type: 'changed', count: 1, emailIds: [], undo: { type: 'archive', token: 't' } } })} />))
    expect(screen.getByText('已撤销')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument()
    const fresh = setup()
    fresh.client.undoArchive.mockRejectedValue(new MailxClientError({ code: 'notFound', message: '', field: null }))
    rerender(fresh.view(<ToolRow tool={tool({ callId: 'k2', summary: { type: 'changed', count: 1, emailIds: [], undo: { type: 'archive', token: 't' } } })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument())
    expect(client.undoArchive).not.toHaveBeenCalled()
  })

  it('takes the undo button away after a minute', () => {
    vi.useFakeTimers()
    const { view } = setup()
    render(view(<ToolRow tool={tool({ settledAt: Date.now(), summary: { type: 'changed', count: 1, emailIds: [], undo: { type: 'archive', token: 't' } } })} />))
    expect(screen.getByRole('button', { name: '撤销' })).toBeInTheDocument()
    act(() => { vi.advanceTimersByTime(UNDO_WINDOW_MS + 10) })
    expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument()
  })

  it('shows a written draft as a card that opens it', async () => {
    const { client, view, onOpenDraft } = setup()
    client.getDraft.mockResolvedValue({ to: [{ name: '赵六', address: 'zhao@example.com' }] } as Draft)
    render(view(<ToolRow tool={tool({ name: 'draft_create', summary: { type: 'draft', draftId: 'd1', subject: '会议纪要' } })} />))
    expect(screen.getByText('会议纪要')).toBeInTheDocument()
    expect(await screen.findByText('赵六')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '打开草稿' }))
    expect(onOpenDraft).toHaveBeenCalledWith('d1')
  })

  it.each([
    ['reminders_list', '正在查看提醒与待跟进…', '查看了 2 条提醒'],
    ['calendar_items_list', '正在查看邮件日程与待办…', '找到了 2 条日程或待办'],
  ])('describes %s with its found count', (name, running, done) => {
    const { view } = setup()
    const { rerender } = render(view(<ToolRow tool={tool({ name, status: 'running', summary: { type: 'pending' } })} />))
    expect(screen.getByText(running)).toBeInTheDocument()
    rerender(view(<ToolRow tool={tool({ name, summary: { type: 'found', count: 2 } })} />))
    expect(screen.getByText(done)).toBeInTheDocument()
  })

  it('undoes snooze, watchReply, remindersDismiss, and actionItems tool actions', async () => {
    const snoozeEnv = setup()
    const { unmount: unmountSnooze } = render(snoozeEnv.view(<ToolRow tool={tool({
      callId: 'sn1',
      name: 'mail_snooze',
      summary: { type: 'changed', count: 1, emailIds: ['m1'], undo: { type: 'snooze', token: 'sn-tok' } },
    })} />))
    expect(screen.getByText('更新了 1 封的延后提醒')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(snoozeEnv.client.undoSnooze).toHaveBeenCalledWith('sn-tok')
    await waitFor(() => expect(snoozeEnv.markUndone).toHaveBeenCalledWith('sn1'))
    unmountSnooze()

    const watchEnv = setup()
    const { unmount: unmountWatch } = render(watchEnv.view(<ToolRow tool={tool({
      callId: 'wr1',
      name: 'mail_watch_reply',
      summary: { type: 'changed', count: 1, emailIds: ['m2'], undo: { type: 'watchReply', token: 'wr-tok' } },
    })} />))
    expect(screen.getByText('更新了 1 封的等待回复提醒')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(watchEnv.client.undoWatchReply).toHaveBeenCalledWith('wr-tok')
    await waitFor(() => expect(watchEnv.markUndone).toHaveBeenCalledWith('wr1'))
    unmountWatch()

    const dismissEnv = setup()
    const { unmount: unmountDismiss } = render(dismissEnv.view(<ToolRow tool={tool({
      callId: 'dm1',
      name: 'reminders_dismiss',
      summary: {
        type: 'changed',
        count: 3,
        emailIds: ['m1', 'm2', 'm3'],
        undo: {
          type: 'remindersDismiss',
          snoozeToken: 'sn-2',
          watchReplyToken: 'wr-2',
          awaitingReplyEmailIds: ['m3'],
        },
      },
    })} />))
    expect(screen.getByText('消除了 3 条提醒')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(dismissEnv.markUndone).toHaveBeenCalledWith('dm1'))
    expect(dismissEnv.client.undoSnooze).toHaveBeenCalledWith('sn-2')
    expect(dismissEnv.client.undoWatchReply).toHaveBeenCalledWith('wr-2')
    expect(dismissEnv.client.setReplyDismissed).toHaveBeenCalledWith(['m3'], false)
    unmountDismiss()

    const actionEnv = setup()
    const actionQueryClient = createQueryClient()
    const invalidateSpy = vi.spyOn(actionQueryClient, 'invalidateQueries')
    render(
      <QueryClientProvider client={actionQueryClient}>
        {actionEnv.view(<ToolRow tool={tool({
          callId: 'ai1',
          name: 'action_item_set_status',
          summary: {
            type: 'changed',
            count: 2,
            emailIds: ['m4'],
            undo: {
              type: 'actionItems',
              restore: [
                { emailId: 'm4', itemId: 'ics:1', status: 'pending' },
                { emailId: 'm4', itemId: 'rule:0:abc', status: 'dismissed' },
              ],
            },
          },
        })} />)}
      </QueryClientProvider>,
    )
    expect(screen.getByText('更新了 2 条日程或待办的状态')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(actionEnv.markUndone).toHaveBeenCalledWith('ai1'))
    expect(actionEnv.client.setActionItemStatus).toHaveBeenCalledWith('m4', 'ics:1', 'pending')
    expect(actionEnv.client.setActionItemStatus).toHaveBeenCalledWith('m4', 'rule:0:abc', 'dismissed')
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: mailKeys.overviews() })
  })

  it('hides Undo for multi-source local moves without batchId or sourceFolderId', () => {
    const env = setup()
    render(env.view(<ToolRow tool={tool({
      callId: 'mv-multi',
      name: 'mail_move',
      summary: {
        type: 'changed',
        count: 2,
        emailIds: ['m1', 'm2'],
        undo: { type: 'move', batchId: null, undoUntil: null, emailIds: ['m1', 'm2'], sourceFolderId: null },
      },
    })} />))
    expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument()
  })

  it('renders mail_read_batch label cleanly', () => {
    const env = setup()
    render(env.view(<ToolRow tool={tool({
      callId: 'rb1',
      name: 'mail_read_batch',
      summary: { type: 'read', emailIds: ['m1', 'm2', 'm3'] },
    })} />))
    expect(screen.getByText('批量阅读了 3 封邮件')).toBeInTheDocument()
  })

  it('handles partial notFound, transient retry without replaying one-use tokens, and all-notFound on compound undo', async () => {
    const notFound = new MailxClientError({ code: 'notFound', message: 'gone', field: null })
    const transient = new MailxClientError({ code: 'internal', message: 'busy', field: null })

    // 1. Mixed success + notFound marks undone instead of hiding the button.
    const mixedEnv = setup()
    mixedEnv.client.undoSnooze.mockRejectedValueOnce(notFound)
    mixedEnv.client.undoWatchReply.mockResolvedValueOnce(undefined)
    const { unmount: unmountMixed } = render(mixedEnv.view(<ToolRow tool={tool({
      callId: 'mix1',
      name: 'reminders_dismiss',
      summary: {
        type: 'changed',
        count: 2,
        emailIds: ['m1', 'm2'],
        undo: { type: 'remindersDismiss', snoozeToken: 'expired-sn', watchReplyToken: 'live-wr', awaitingReplyEmailIds: [] },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(mixedEnv.markUndone).toHaveBeenCalledWith('mix1'))
    unmountMixed()

    // 2. Transient error on one sub-step retries ONLY the failed sub-step, never replaying consumed snoozeToken.
    const retryEnv = setup()
    retryEnv.client.undoSnooze.mockResolvedValueOnce(undefined)
    retryEnv.client.setReplyDismissed.mockRejectedValueOnce(transient).mockResolvedValueOnce(undefined)
    const { unmount: unmountRetry } = render(retryEnv.view(<ToolRow tool={tool({
      callId: 'ret1',
      name: 'reminders_dismiss',
      summary: {
        type: 'changed',
        count: 2,
        emailIds: ['m1', 'm3'],
        undo: { type: 'remindersDismiss', snoozeToken: 'once-sn', watchReplyToken: null, awaitingReplyEmailIds: ['m3'] },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(retryEnv.client.undoSnooze).toHaveBeenCalledTimes(1))
    expect(retryEnv.client.setReplyDismissed).toHaveBeenCalledTimes(1)
    expect(retryEnv.markUndone).not.toHaveBeenCalled()

    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(retryEnv.markUndone).toHaveBeenCalledWith('ret1'))
    expect(retryEnv.client.undoSnooze).toHaveBeenCalledTimes(1)
    expect(retryEnv.client.setReplyDismissed).toHaveBeenCalledTimes(2)
    unmountRetry()

    // 3. All-notFound removes the Undo button without marking undone.
    const goneEnv = setup()
    goneEnv.client.undoSnooze.mockRejectedValueOnce(notFound)
    goneEnv.client.undoWatchReply.mockRejectedValueOnce(notFound)
    render(goneEnv.view(<ToolRow tool={tool({
      callId: 'gone1',
      name: 'reminders_dismiss',
      summary: {
        type: 'changed',
        count: 2,
        emailIds: ['m1', 'm2'],
        undo: { type: 'remindersDismiss', snoozeToken: 'old-sn', watchReplyToken: 'old-wr', awaitingReplyEmailIds: [] },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument())
    expect(goneEnv.markUndone).not.toHaveBeenCalled()
  })

  it('uses English singular and plural counts for reminder and calendar tools', async () => {
    await i18n.changeLanguage('en')
    try {
      expect(toolLabel(tool({ name: 'reminders_list', summary: { type: 'found', count: 1 } }))).toBe('Found 1 reminder')
      expect(toolLabel(tool({ name: 'reminders_list', summary: { type: 'found', count: 2 } }))).toBe('Found 2 reminders')
      expect(toolLabel(tool({ name: 'calendar_items_list', summary: { type: 'found', count: 1 } }))).toBe('Found 1 event or task')
      expect(toolLabel(tool({ name: 'calendar_items_list', summary: { type: 'found', count: 2 } }))).toBe('Found 2 events or tasks')
      expect(toolLabel(tool({ name: 'mail_snooze', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Updated snooze on 1 email')
      expect(toolLabel(tool({ name: 'mail_snooze', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Updated snooze on 2 emails')
      expect(toolLabel(tool({ name: 'mail_watch_reply', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Updated reply watch on 1 email')
      expect(toolLabel(tool({ name: 'mail_watch_reply', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Updated reply watch on 2 emails')
      expect(toolLabel(tool({ name: 'reminders_dismiss', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Dismissed 1 reminder')
      expect(toolLabel(tool({ name: 'reminders_dismiss', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Dismissed 2 reminders')
      expect(toolLabel(tool({ name: 'action_item_set_status', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Updated status on 1 item')
      expect(toolLabel(tool({ name: 'action_item_set_status', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Updated status on 2 items')
      expect(toolLabel(tool({ name: 'mail_move', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Moved 1 email')
      expect(toolLabel(tool({ name: 'mail_move', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Moved 2 emails')
      expect(toolLabel(tool({ name: 'mail_folder_create', summary: { type: 'done' } }))).toBe('Created folder')
      expect(toolLabel(tool({ name: 'mail_save_to_local', summary: { type: 'changed', count: 1, emailIds: [], undo: null } }))).toBe('Copied 1 email to Local Folders')
      expect(toolLabel(tool({ name: 'mail_save_to_local', summary: { type: 'changed', count: 2, emailIds: [], undo: null } }))).toBe('Copied 2 emails to Local Folders')
    } finally {
      await i18n.changeLanguage('zh-CN')
    }
  })

  it('undoes queued server moves via undoMove, local moves via moveEmails, and hides on alreadyMoving', async () => {
    const futureUntil = new Date(Date.now() + 50_000).toISOString()
    const serverMoveEnv = setup()
    const serverQc = createQueryClient()
    const invSpy = vi.spyOn(serverQc, 'invalidateQueries')
    const { unmount: unmountServer } = render(
      <QueryClientProvider client={serverQc}>
        {serverMoveEnv.view(<ToolRow tool={tool({
          callId: 'mv1',
          name: 'mail_move',
          summary: {
            type: 'changed',
            count: 2,
            emailIds: ['m1', 'm2'],
            undo: { type: 'move', batchId: 'batch-1', undoUntil: futureUntil, emailIds: ['m1', 'm2'], sourceFolderId: 'inbox' },
          },
        })} />)}
      </QueryClientProvider>,
    )
    expect(screen.getByText('移动了 2 封邮件')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(serverMoveEnv.markUndone).toHaveBeenCalledWith('mv1'))
    expect(serverMoveEnv.client.undoMove).toHaveBeenCalledWith('batch-1')
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.emailLists() })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.emailDetails() })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.tree() })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.conversations() })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.reminders() })
    unmountServer()

    // Skewed server wall-clock undoUntil in the past must not hide Undo while client settledAt is fresh.
    const skewedMoveEnv = setup()
    const { unmount: unmountSkewed } = render(skewedMoveEnv.view(<ToolRow tool={tool({
      callId: 'mv-skew',
      name: 'mail_move',
      settledAt: Date.now(),
      summary: {
        type: 'changed',
        count: 1,
        emailIds: ['m1'],
        undo: { type: 'move', batchId: 'batch-skew', undoUntil: new Date(Date.now() - 120_000).toISOString(), emailIds: ['m1'], sourceFolderId: 'inbox' },
      },
    })} />))
    expect(screen.getByRole('button', { name: '撤销' })).toBeInTheDocument()
    unmountSkewed()

    // Immediate local folder move undoes by moving back to sourceFolderId.
    const localMoveEnv = setup()
    const { unmount: unmountLocal } = render(localMoveEnv.view(<ToolRow tool={tool({
      callId: 'mv2',
      name: 'mail_move',
      summary: {
        type: 'changed',
        count: 1,
        emailIds: ['lm1'],
        undo: { type: 'move', batchId: null, undoUntil: null, emailIds: ['lm1'], sourceFolderId: 'local-src' },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(localMoveEnv.markUndone).toHaveBeenCalledWith('mv2'))
    expect(localMoveEnv.client.moveEmails).toHaveBeenCalledWith(['lm1'], 'local-src', true)
    unmountLocal()

    // alreadyMoving hides the Undo button cleanly without marking undone.
    const lateMoveEnv = setup()
    lateMoveEnv.client.undoMove.mockRejectedValueOnce(new MailxClientError({ code: 'alreadyMoving', message: 'started', field: null }))
    render(lateMoveEnv.view(<ToolRow tool={tool({
      callId: 'mv3',
      name: 'mail_move',
      summary: {
        type: 'changed',
        count: 1,
        emailIds: ['m1'],
        undo: { type: 'move', batchId: 'batch-late', undoUntil: futureUntil, emailIds: ['m1'], sourceFolderId: 'inbox' },
      },
    })} />))
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument())
    expect(lateMoveEnv.markUndone).not.toHaveBeenCalled()
  })

  it('undoes mail_set_category via restoreEmailsCategory and invalidates category caches', async () => {
    const catEnv = setup()
    const qc = createQueryClient()
    const invSpy = vi.spyOn(qc, 'invalidateQueries')
    render(
      <QueryClientProvider client={qc}>
        {catEnv.view(<ToolRow tool={tool({
          callId: 'cat-1',
          name: 'mail_set_category',
          summary: {
            type: 'changed',
            count: 2,
            emailIds: ['m1', 'm2'],
            undo: {
              type: 'category',
              restore: [
                { emailId: 'm1', category: null },
                { emailId: 'm2', category: 'notifications' },
              ],
            },
          },
        })} />)}
      </QueryClientProvider>,
    )
    expect(screen.getByText('调整了 2 封邮件的分类')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(catEnv.markUndone).toHaveBeenCalledWith('cat-1'))
    expect(catEnv.client.restoreEmailsCategory).toHaveBeenCalledWith({
      entries: [
        { emailId: 'm1', category: null },
        { emailId: 'm2', category: 'notifications' },
      ],
    })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: categoryKeys.all })
    expect(invSpy).toHaveBeenCalledWith({ queryKey: mailKeys.overviews() })
  })
})

const turn = (over: Partial<ChatTurn>): ChatTurn => ({
  state: 'completed', text: '', tools: [], confirms: [], answers: {}, pendingId: null, error: null, finishedReason: 'stop', finishedAt: new Date(), ...over,
})
const reply = (over: Partial<ChatTurn>): ChatMessage => ({ id: 'r', role: 'assistant', turn: turn(over) })

describe('ChatMessages', () => {
  it('renders markdown as elements, shows HTML as text, and opens links outside the app', async () => {
    const { client, view } = setup()
    render(view(<ChatMessages messages={[
      { id: 'u', role: 'user', text: '你好' },
      reply({ text: '看 **重点**：\n\n- 第一项\n- 第二项\n\n<img src=x onerror=alert(1)> [文档](https://example.com/a) [坏](javascript:alert(1))' }),
    ]} />))
    expect(screen.getByRole('log')).toBeInTheDocument()
    expect(screen.getByText('重点').tagName).toBe('STRONG')
    expect(screen.getAllByRole('listitem')).toHaveLength(2)
    expect(document.querySelector('img')).toBeNull()
    expect(screen.getByText(/<img src=x onerror=alert\(1\)>/)).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: '坏' })).not.toBeInTheDocument()
    const link = screen.getByRole('link', { name: '文档' })
    expect(link).toHaveAttribute('title', 'https://example.com/a')
    await userEvent.click(link)
    expect(client.openExternalLink).toHaveBeenCalledWith('https://example.com/a')
  })

  it('says 已停止 for a stopped reply and offers 重试 only on the last failed one', async () => {
    const { view, retry } = setup()
    const { rerender } = render(view(<ChatMessages messages={[reply({ state: 'canceled', text: '写到一半' })]} />))
    expect(screen.getByText('已停止')).toBeInTheDocument()
    rerender(view(<ChatMessages messages={[reply({ state: 'failed', error: 'aiNetwork', finishedReason: null })]} />))
    expect(screen.getByRole('alert')).toHaveTextContent('连不上服务商')
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(retry).toHaveBeenCalledTimes(1)
  })

  it('shows a quiet compaction notice and context-appropriate inline recovery actions', async () => {
    const { view, newChat, openSettings, retry } = setup()
    const { rerender } = render(view(<ChatMessages messages={[reply({ compacted: true, text: '已汇总。' })]} />))
    expect(screen.getByText('已自动整理早期对话以继续')).toBeInTheDocument()

    rerender(view(<ChatMessages messages={[reply({ state: 'failed', error: 'assistantContextFull', finishedReason: null })]} />))
    expect(screen.getByRole('alert')).toHaveTextContent('这段对话已超出模型上下文上限，请开启新对话')
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '新对话' }))
    expect(newChat).toHaveBeenCalledTimes(1)

    rerender(view(<ChatMessages messages={[reply({ state: 'failed', error: 'aiKeyRejected', finishedReason: null })]} />))
    expect(screen.getByRole('alert')).toHaveTextContent('密钥无效或没有权限')
    await userEvent.click(screen.getByRole('button', { name: '打开 AI 设置' }))
    expect(openSettings).toHaveBeenCalledTimes(1)

    rerender(view(<ChatMessages messages={[reply({ state: 'failed', error: 'aiToolsUnsupported', finishedReason: null })]} />))
    expect(screen.getByRole('alert')).toHaveTextContent('当前模型不支持工具调用，请在设置中更换模型')
    expect(screen.getByRole('button', { name: '打开 AI 设置' })).toBeInTheDocument()

    rerender(view(<ChatMessages messages={[reply({ state: 'failed', error: 'aiTimeout', finishedReason: null, saved: { outcomes: [] } })]} />))
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(retry).toHaveBeenCalledTimes(1)

    rerender(view(<ChatMessages messages={[reply({
      state: 'failed',
      error: 'aiTimeout',
      finishedReason: null,
      tools: [{ callId: 't1', name: 'mail_archive', status: 'done', summary: { type: 'changed', count: 1, emailIds: ['e1'], undo: null }, at: 0, settledAt: 0 }],
    })]} />))
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('shows the thinking line before anything arrives', () => {
    const { view } = setup()
    render(view(<ChatMessages messages={[reply({ state: 'starting', finishedReason: null, finishedAt: null })]} />))
    expect(screen.getByText('正在思考…')).toBeInTheDocument()
  })

  it('answers a confirmation through the host and folds the card', async () => {
    const { view, respond } = setup()
    const request = { action: 'send' as const, tool: 'outbox_send', details: { type: 'outbox' as const, retry: false, senderAddress: 'me@example.com', subject: '周报', recipients: ['a@example.com'], recipientCount: 1 } }
    const waiting = reply({ state: 'awaitingConfirmation', confirms: [{ requestId: 'q', callId: 'k', request, at: 0 }], pendingId: 'q', finishedReason: null })
    const { rerender } = render(view(<ChatMessages messages={[waiting]} />))
    expect(screen.getByRole('group', { name: '取消发送？' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消发送' }))
    expect(respond).toHaveBeenCalledWith(true)
    rerender(view(<ChatMessages messages={[reply({ confirms: [{ requestId: 'q', callId: 'k', request, at: 0 }], answers: { q: true } })]} />))
    expect(screen.getByText('已同意 · 已取消发送')).toBeInTheDocument()
  })

  it('renders category, template, and archiveCategory confirmations and surfaces Undo after approval', async () => {
    const { client, view, markUndone } = setup()
    const archiveReq = {
      action: 'organize' as const,
      tool: 'mail_archive',
      details: {
        type: 'organize' as const,
        change: { type: 'archiveCategory' as const, categoryId: 'notifications', categoryName: 'Notifications', capped: true },
        count: 200,
        subjects: ['告警 1'],
      },
    }
    const { rerender } = render(view(<ChatMessages messages={[reply({
      state: 'awaitingConfirmation',
      confirms: [{ requestId: 'q-arch', callId: 'k-arch', request: archiveReq, at: 0 }],
      pendingId: 'q-arch',
      finishedReason: null,
    })]} />))
    expect(screen.getByRole('group', { name: '按分类批量归档这些邮件？' })).toBeInTheDocument()
    expect(screen.getByText(/超过 200 封/)).toBeInTheDocument()

    // Once approved and completed with an archive undo token, the folded confirm line still offers Undo.
    rerender(view(<ChatMessages messages={[reply({
      confirms: [{ requestId: 'q-arch', callId: 'k-arch', request: archiveReq, at: 0 }],
      answers: { 'q-arch': true },
      tools: [tool({
        callId: 'k-arch',
        name: 'mail_archive',
        summary: { type: 'changed', count: 200, emailIds: ['m1'], undo: { type: 'archive', token: 'cat-arch-tok' } },
      })],
    })]} />))
    expect(screen.getByText('已同意 · 已整理')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(client.undoArchive).toHaveBeenCalledWith('cat-arch-tok')
    await waitFor(() => expect(markUndone).toHaveBeenCalledWith('k-arch'))

    const catReq = {
      action: 'category' as const,
      tool: 'categories_upsert',
      details: {
        type: 'category' as const,
        change: 'create' as const,
        name: '财务账单',
        icon: 'finance' as const,
        color: '#0891b2',
        enabled: true,
        foldInFocused: true,
        muteNotifications: true,
        autoRuleSenders: ['billing.example.com'],
        autoRuleKeywords: ['发票'],
        warnings: ['muteNotification' as const, 'foldInFocused' as const],
      },
    }
    rerender(view(<ChatMessages messages={[reply({
      state: 'awaitingConfirmation',
      confirms: [{ requestId: 'q-cat', callId: 'k-cat', request: catReq, at: 0 }],
      pendingId: 'q-cat',
      finishedReason: null,
    })]} />))
    expect(screen.getByRole('group', { name: '新建这个收件箱分类？' })).toBeInTheDocument()
    expect(screen.getByText('财务账单')).toBeInTheDocument()
    expect(screen.getByText('billing.example.com')).toBeInTheDocument()

    const tmplReq = {
      action: 'template' as const,
      tool: 'templates_save',
      details: {
        type: 'template' as const,
        change: 'create' as const,
        name: '跟进模板',
        subject: '跟进 {{today}}',
        variables: ['today', 'recipientName'],
        bodyPreview: '你好，请查收本周进展。',
      },
    }
    rerender(view(<ChatMessages messages={[reply({
      state: 'awaitingConfirmation',
      confirms: [{ requestId: 'q-tmpl', callId: 'k-tmpl', request: tmplReq, at: 0 }],
      pendingId: 'q-tmpl',
      finishedReason: null,
    })]} />))
    expect(screen.getByRole('group', { name: '新建这个邮件模板？' })).toBeInTheDocument()
    expect(screen.getByText('{{today}}、{{recipientName}}')).toBeInTheDocument()
  })
})

describe('message actions', () => {
  const at = new Date(2026, 10, 26, 9, 5).getTime()
  const actions = (row: HTMLElement) => within(within(row).getByRole('group', { name: '消息操作' }))

  it('copies a message and shows when it was said', async () => {
    const user = userEvent.setup()
    const { view } = setup()
    render(view(<ChatMessages messages={[{ id: 'u', role: 'user', text: '这周有哪些待办？', at }, reply({ text: '有两件。' })]} />))
    const question = actions(screen.getByText('这周有哪些待办？').parentElement!)
    expect(question.getByText('09:05')).toHaveAttribute('dateTime', new Date(at).toISOString())
    await user.click(question.getByRole('button', { name: '复制' }))
    expect(await navigator.clipboard.readText()).toBe('这周有哪些待办？')
    await user.click(actions(screen.getByText('有两件。').closest('.group') as HTMLElement).getByRole('button', { name: '复制' }))
    expect(await navigator.clipboard.readText()).toBe('有两件。')
  })

  it('rewords a message of yours in place, and only where nothing after it changed mail', async () => {
    const user = userEvent.setup()
    const { view, onEdit } = setup()
    const archived = reply({ text: '已归档', tools: [tool({ summary: { type: 'changed', count: 1, emailIds: ['e'], undo: null } as never })] })
    render(view(<ChatMessages messages={[
      { id: 'u0', role: 'user', text: '归档旧邮件', at }, { ...archived, id: 'r0' },
      { id: 'u1', role: 'user', text: '总结一下', at }, reply({ text: '好的' }),
    ]} />))
    // Before the archive: no edit, since what it did would stay done.
    expect(actions(screen.getByText('归档旧邮件').parentElement!).queryByRole('button', { name: '编辑' })).toBeNull()
    await user.click(actions(screen.getByText('总结一下').parentElement!).getByRole('button', { name: '编辑' }))
    const field = screen.getByRole('textbox', { name: '编辑消息' })
    expect(field).toHaveValue('总结一下')
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled()
    await user.type(field, '，简短些{Enter}')
    expect(onEdit).toHaveBeenCalledWith('u1', '总结一下，简短些')
    expect(screen.queryByRole('textbox', { name: '编辑消息' })).not.toBeInTheDocument()
    await user.click(actions(screen.getByText('总结一下').parentElement!).getByRole('button', { name: '编辑' }))
    await user.keyboard('{Escape}')
    expect(screen.getByText('总结一下')).toBeInTheDocument()
    expect(onEdit).toHaveBeenCalledTimes(1)
  })

  it('regenerates only the last reply, and never one that changed mail', async () => {
    const { view, regenerate } = setup()
    const { rerender } = render(view(<ChatMessages messages={[
      { ...reply({ text: '第一次' }), id: 'r0' }, { id: 'u', role: 'user', text: '再说说' }, reply({ text: '第二次' }),
    ]} />))
    expect(screen.getAllByRole('button', { name: '重新生成' })).toHaveLength(1)
    await userEvent.click(screen.getByRole('button', { name: '重新生成' }))
    expect(regenerate).toHaveBeenCalledTimes(1)
    rerender(view(<ChatMessages messages={[reply({ text: '已归档', tools: [tool({ summary: { type: 'changed', count: 2 } as never })] })]} />))
    expect(screen.queryByRole('button', { name: '重新生成' })).not.toBeInTheDocument()
  })

  it('goes on with a reply that stopped short, and offers nothing while one is written', async () => {
    const { view, continueReply } = setup()
    const { rerender } = render(view(<ChatMessages messages={[reply({ text: '完整的回答' })]} />))
    expect(screen.queryByRole('button', { name: '继续生成' })).not.toBeInTheDocument()
    rerender(view(<ChatMessages messages={[reply({ state: 'canceled', text: '写到一半' })]} />))
    await userEvent.click(screen.getByRole('button', { name: '继续生成' }))
    expect(continueReply).toHaveBeenCalledTimes(1)
    rerender(view(<ChatMessages messages={[reply({ state: 'running', text: '正在写', finishedReason: null, finishedAt: null })]} />))
    expect(screen.queryByRole('group', { name: '消息操作' })).not.toBeInTheDocument()
  })
})
