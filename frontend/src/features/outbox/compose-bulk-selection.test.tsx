import type { DraftSummary, OutboxItem } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { Workbench } from '@/features/mail/workbench'
import { withTitleBar } from '@/test/title-bar'
import { MailxClientError } from '@/lib/mailx-client'
import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { DraftList, OutboxList } from './compose-lists'

function draft(id: string, subject: string, accountId = 'acc-1'): DraftSummary {
  return {
    id,
    accountId,
    senderAddress: null,
    kind: 'new',
    sourceEmailId: null,
    to: [{ name: 'Alice', address: 'alice@example.com' }],
    subject,
    preview: '',
    revision: 1,
    origin: 'user',
    updatedAt: '2026-12-01T08:00:00Z',
  }
}

function outboxItem(id: string, overrides: Partial<OutboxItem> = {}): OutboxItem {
  return {
    id,
    draftId: `draft-${id}`,
    accountId: 'acc-1',
    senderEmailAddress: 'me@example.com',
    messageId: `<${id}@example.com>`,
    subject: `发件箱 ${id}`,
    recipients: ['bob@example.com'],
    recipientCount: 1,
    state: 'queued',
    attempts: 0,
    notBefore: '2099-01-01T08:00:00Z',
    scheduledAt: null,
    dataStartedAt: null,
    nextAttemptAt: null,
    firstQueuedAt: '2026-12-01T08:00:00Z',
    acceptedAt: null,
    error: null,
    serverReply: null,
    serverCopyMessageId: null,
    copyStatus: 'notNeeded',
    copyError: null,
    resolution: null,
    supersededBy: null,
    createdAt: '2026-12-01T08:00:00Z',
    updatedAt: '2026-12-01T08:00:00Z',
    ...overrides,
  }
}

describe('draft list multi-select', () => {
  it('picks drafts via header button or Ctrl+click, confirms bulk delete, and leaves selection on success', async () => {
    const client = testClient()
    const onSelect = vi.fn()
    const user = userEvent.setup()
    render(
      <>
        <DraftList
          client={client}
          drafts={[draft('d1', '第一封'), draft('d2', '第二封'), draft('d3', '第三封')]}
          loading={false}
          error={null}
          accounts={null}
          selectedId={null}
          onSelect={onSelect}
        />
        <Toaster />
      </>,
    )

    // Ctrl+click enters selection implicitly without opening the draft.
    await user.keyboard('{Control>}')
    await user.click(screen.getByText('第一封'))
    await user.keyboard('{/Control}')
    expect(onSelect).not.toHaveBeenCalled()
    expect(screen.getByRole('toolbar', { name: '所选草稿的操作' })).toBeInTheDocument()
    const rows = screen.getAllByRole('checkbox')
    expect(rows[0]).toHaveAttribute('aria-checked', 'true')
    expect(rows[1]).toHaveAttribute('aria-checked', 'false')

    // Shift+click extends range from d1 to d3.
    await user.keyboard('{Shift>}')
    await user.click(rows[2])
    await user.keyboard('{/Shift}')
    expect(screen.getByText('已选 3 封')).toBeInTheDocument()

    // Deselect d2 and delete d1 & d3.
    await user.click(rows[1])
    await user.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('删除 2 份草稿？')).toBeInTheDocument()
    await user.click(within(dialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledTimes(2))
    expect(client.deleteDraft.mock.calls.map(([id]) => id)).toEqual(['d1', 'd3'])
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: '所选草稿的操作' })).not.toBeInTheDocument())
  })

  it('keeps draftLocked items picked with a localized reason and exits on Escape', async () => {
    const client = testClient()
    client.deleteDraft.mockImplementation(async (id: string) => {
      if (id === 'd2') throw new MailxClientError({ code: 'draftLocked', message: 'locked', field: null })
    })
    const user = userEvent.setup()
    render(
      <>
        <DraftList
          client={client}
          drafts={[draft('d1', '第一封'), draft('d2', '第二封')]}
          loading={false}
          error={null}
          accounts={null}
          selectedId={null}
          onSelect={vi.fn()}
        />
        <Toaster />
      </>,
    )

    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(screen.getByRole('button', { name: '全选' }))
    await user.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    await user.click(within(dialog).getByRole('button', { name: '删除' }))

    expect((await screen.findAllByText('有 1 份草稿未能删除')).length).toBeGreaterThan(0)
    expect((await screen.findAllByText('这封邮件已在发送队列中，不能删除')).length).toBeGreaterThan(0)
    expect(screen.getAllByRole('checkbox').map((r) => r.getAttribute('aria-checked'))).toEqual(['false', 'true'])

    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('toolbar', { name: '所选草稿的操作' })).not.toBeInTheDocument())
  })
})

describe('outbox list multi-select', () => {
  it('batch-cancels queued items, sends scheduled/retry items now, and protects sending/unknown items on delete', async () => {
    const client = testClient()
    client.cancelOutbox.mockResolvedValue(outboxItem('q1', { state: 'canceled' }))
    client.sendOutboxNow.mockResolvedValue(outboxItem('s1', { state: 'queued', scheduledAt: null }))
    client.retryOutboxNow.mockResolvedValue(outboxItem('r1', { state: 'queued', nextAttemptAt: null }))
    client.deleteOutbox.mockResolvedValue(undefined)
    const user = userEvent.setup()

    const items: OutboxItem[] = [
      outboxItem('s1', { subject: '定时邮件', scheduledAt: '2099-05-01T10:00:00Z' }),
      outboxItem('r1', { subject: '等待重试', nextAttemptAt: '2099-05-01T08:05:00Z' }),
      outboxItem('f1', { subject: '发送失败', state: 'failed' }),
      outboxItem('u1', { subject: '状态未知', state: 'unknown' }),
      outboxItem('ing1', { subject: '发送中', state: 'sending' }),
    ]

    render(
      <>
        <OutboxList
          client={client}
          items={items}
          loading={false}
          error={null}
          accounts={null}
          selectedId={null}
          onSelect={vi.fn()}
        />
        <Toaster />
      </>,
    )

    await user.click(screen.getByRole('button', { name: '选择' }))
    const toolbar = () => within(screen.getByRole('toolbar', { name: '所选发件箱邮件的操作' }))

    // Pick scheduled + retry items and trigger send/retry now.
    const rows = () => screen.getAllByRole('checkbox')
    await user.click(rows()[0])
    await user.click(rows()[1])
    await user.click(toolbar().getByRole('button', { name: '立即发送 / 重试' }))
    await waitFor(() => expect(client.sendOutboxNow).toHaveBeenCalledWith('s1'))
    expect(client.retryOutboxNow).toHaveBeenCalledWith('r1')
    expect(await screen.findByText('已触发立即发送 2 封邮件')).toBeInTheDocument()

    // Re-enter selection, select all, and batch cancel only queued items (s1, r1); non-queued remain picked.
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(toolbar().getByRole('button', { name: '全选' }))
    await user.click(toolbar().getByRole('button', { name: '取消发送' }))
    await waitFor(() => expect(client.cancelOutbox).toHaveBeenCalledTimes(2))
    expect(client.cancelOutbox.mock.calls.map(([id]) => id)).toEqual(['s1', 'r1'])
    expect(await screen.findByText('已取消 2 封，另有 3 封不处于可取消状态')).toBeInTheDocument()
    // f1, u1, ing1 stay picked.
    expect(toolbar().getByText('已选 3 封')).toBeInTheDocument()

    // Delete now: only f1 is deletable; u1 & ing1 are protected and kept selected.
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('删除 1 封未发送邮件？')).toBeInTheDocument()
    expect(within(dialog).getByText(/另有 2 封正在发送、状态未知或已发出的邮件会保持保留/)).toBeInTheDocument()
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteOutbox).toHaveBeenCalledExactlyOnceWith('f1'))
    expect(toolbar().getByText('已选 2 封')).toBeInTheDocument()
    // Only unknown & sending remain picked -> Delete button is disabled.
    expect(toolbar().getByRole('button', { name: '删除' })).toBeDisabled()
  })
})

describe('workbench reader SelectionSummary for drafts and outbox', () => {
  it('switches the right-hand reader pane to SelectionSummary while picking drafts or outbox items', async () => {
    const account = exampleAccount({ id: 'acc-1', displayName: '工作邮箱' })
    const client = testClient([account])
    client.listDrafts.mockResolvedValue([draft('d1', '第一份草稿', account.id), draft('d2', '第二份草稿', account.id)])
    client.listOutbox.mockResolvedValue([outboxItem('o1', { accountId: account.id, subject: '排队邮件', state: 'failed' })])
    const user = userEvent.setup()

    render(withTitleBar(<><Workbench client={client} /><Toaster /></>))
    await user.click(await screen.findByRole('button', { name: /草稿/ }))
    await screen.findByText('第一份草稿')

    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(screen.getAllByRole('checkbox')[0])
    expect(await screen.findByText('已选择 1 份草稿')).toBeInTheDocument()

    // Switch to Outbox -> Drafts selection exits automatically, Outbox selection shows summary too.
    await user.click(screen.getByRole('button', { name: /发件箱/ }))
    await screen.findByText('排队邮件')
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(screen.getAllByRole('checkbox')[0])
    expect(await screen.findByText('已选择 1 封发件箱邮件')).toBeInTheDocument()
  })
})
