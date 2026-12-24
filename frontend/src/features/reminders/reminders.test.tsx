import { render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import { withTitleBar } from '@/test/title-bar'
import type { ReminderItem } from '@/generated/accounts'
import { ReminderTopBanner } from './reminder-top-banner'
import { RemindersTitleButton } from './reminders-title-button'
import { WatchReplyMenu } from '@/features/composer/watch-reply-menu'

const watchItem: ReminderItem = {
  id: 'watchReply:acc-1:m:sent-1',
  kind: 'watchReply',
  accountId: 'acc-1',
  accountName: '工作邮箱',
  emailId: 'email-watch-1',
  counterpart: { name: '李明', address: 'liming@example.com' },
  additionalRecipients: 0,
  subject: 'Q4 报价单',
  messageAt: '2026-12-21T09:00:00.000Z',
  dueAt: '2026-12-24T09:00:00.000Z',
  isDue: true,
}

const snoozeItem: ReminderItem = {
  id: 'snooze:acc-1:m:in-1',
  kind: 'snooze',
  accountId: 'acc-1',
  accountName: '工作邮箱',
  emailId: 'email-snooze-1',
  counterpart: { name: 'Alice', address: 'alice@example.com' },
  additionalRecipients: 0,
  subject: '合同复审',
  messageAt: '2026-12-20T08:00:00.000Z',
  dueAt: '2026-12-24T08:00:00.000Z',
  isDue: true,
}

describe('ReminderTopBanner', () => {
  it('collapses without dismissing when clicking the close button', async () => {
    const user = userEvent.setup()
    const onCollapse = vi.fn()
    const onDismiss = vi.fn()
    const onFollowUp = vi.fn()
    render(
      <TooltipProvider>
        <ReminderTopBanner
          items={[watchItem]}
          onOpen={vi.fn()}
          onFollowUp={onFollowUp}
          onSnooze={vi.fn()}
          onDismiss={onDismiss}
          onCollapse={onCollapse}
          onViewAll={vi.fn()}
        />
      </TooltipProvider>,
    )

    expect(screen.getByText('关注回复已到期')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '收起到标题栏' }))
    expect(onCollapse).toHaveBeenCalledWith([watchItem])
    expect(onDismiss).not.toHaveBeenCalled()

    await user.click(screen.getByRole('button', { name: '去追问' }))
    expect(onFollowUp).toHaveBeenCalledWith(watchItem)
  })

  it('merges multiple due reminders into one summary banner', async () => {
    const user = userEvent.setup()
    const onViewAll = vi.fn()
    const onDismiss = vi.fn()
    render(
      <TooltipProvider>
        <ReminderTopBanner
          items={[watchItem, snoozeItem]}
          onOpen={vi.fn()}
          onFollowUp={vi.fn()}
          onSnooze={vi.fn()}
          onDismiss={onDismiss}
          onCollapse={vi.fn()}
          onViewAll={onViewAll}
        />
      </TooltipProvider>,
    )

    expect(screen.getByText('有 2 条提醒已到期')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '查看全部 (2)' }))
    expect(onViewAll).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('button', { name: '全部已知悉' }))
    expect(onDismiss).toHaveBeenCalledWith([watchItem, snoozeItem])
  })
})

describe('RemindersTitleButton', () => {
  it('stays hidden when 0 due items exist and opens popover when due items exist', async () => {
    const user = userEvent.setup()
    const { rerender } = render(
      <TooltipProvider>
        {withTitleBar(
          <RemindersTitleButton
            items={[]}
            open={false}
            onOpenChange={vi.fn()}
            onOpenItem={vi.fn()}
            onFollowUp={vi.fn()}
            onSnooze={vi.fn()}
            onDismiss={vi.fn()}
            onOpenAllRemindersView={vi.fn()}
          />,
        )}
      </TooltipProvider>,
    )
    expect(screen.queryByRole('button', { name: /待处理提醒/ })).not.toBeInTheDocument()

    const onOpenChange = vi.fn()
    rerender(
      <TooltipProvider>
        {withTitleBar(
          <RemindersTitleButton
            items={[watchItem]}
            open={true}
            onOpenChange={onOpenChange}
            onOpenItem={vi.fn()}
            onFollowUp={vi.fn()}
            onSnooze={vi.fn()}
            onDismiss={vi.fn()}
            onOpenAllRemindersView={vi.fn()}
          />,
        )}
      </TooltipProvider>,
    )

    expect(screen.getByRole('button', { name: /待处理提醒：1 条/ })).toBeInTheDocument()
    expect(await screen.findByText('Q4 报价单')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '查看全部提醒与跟进' }))
    expect(onOpenChange).toHaveBeenCalledWith(false)
  })
})

describe('WatchReplyMenu', () => {
  it('picks a preset watch duration and allows clearing', async () => {
    const user = userEvent.setup()
    const onChange = vi.fn()
    const { rerender } = render(
      <TooltipProvider>
        <WatchReplyMenu value={null} disabled={false} onChange={onChange} />
      </TooltipProvider>,
    )

    await user.click(screen.getByRole('button', { name: '关注回复' }))
    await user.click(await screen.findByRole('button', { name: /3 天后/ }))
    expect(onChange).toHaveBeenCalledTimes(1)
    const picked = onChange.mock.calls[0][0] as Date
    expect(picked).toBeInstanceOf(Date)
    expect(picked.getTime()).toBeGreaterThan(Date.now())

    rerender(
      <TooltipProvider>
        <WatchReplyMenu value={picked} disabled={false} onChange={onChange} />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: /关注回复：/ }))
    await user.click(await screen.findByRole('button', { name: '取消关注回复' }))
    expect(onChange).toHaveBeenLastCalledWith(null)
  })
})
