import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/render'
import { i18n } from '@/i18n'
import { formatFullTime } from '@/features/mail/format'
import type { ConfirmationRequest } from '@/generated/accounts'
import { ConfirmCard, ConfirmOutcomeLine } from './confirm-card'

const SEND: ConfirmationRequest = {
  action: 'send', tool: 'outbox_send',
  details: {
    type: 'send', accountName: '工作邮箱', accountAddress: 'me@example.com',
    to: [{ name: '王五', address: 'wang@example.com' }], cc: [{ name: null, address: 'cc@example.com' }], bcc: [],
    subject: '周报', bodyPreview: '本周完成了三件事……', attachments: [{ fileName: '周报.pdf', size: 2048 }],
    warnings: ['newRecipient', 'notInConversation', 'hasAttachments'],
  },
}
const ORGANIZE: ConfirmationRequest = {
  action: 'organize', tool: 'mail_archive',
  details: { type: 'organize', change: { type: 'archive' }, count: 7, subjects: ['账单', '通知'] },
}

describe('ConfirmCard', () => {
  it('lists what would be sent and the plain-worded warnings, with 取消 focused first', () => {
    render(<ConfirmCard request={SEND} status="waiting" onRespond={vi.fn()} />)
    const card = screen.getByRole('group', { name: '发送这封邮件？' })
    expect(card).toHaveTextContent('工作邮箱 <me@example.com>')
    expect(card).toHaveTextContent('王五 <wang@example.com>')
    expect(card).toHaveTextContent('cc@example.com')
    expect(card).toHaveTextContent('周报')
    expect(card).toHaveTextContent('本周完成了三件事')
    expect(card).toHaveTextContent('周报.pdf (2 KB)')
    for (const warning of ['第一次联系这个地址', '这次对话里没出现过这个收件人', '带有附件']) expect(card).toHaveTextContent(warning)
    expect(screen.getByRole('button', { name: '取消' })).toHaveFocus()
    expect(screen.getByRole('button', { name: '发送' })).toBeInTheDocument()
  })

  it('names the action and the emails for an organize request', () => {
    render(<ConfirmCard request={ORGANIZE} status="waiting" onRespond={vi.fn()} />)
    const card = screen.getByRole('group', { name: '归档这些邮件？' })
    expect(card).toHaveTextContent('7 封邮件')
    expect(card).toHaveTextContent('账单')
    expect(screen.getByRole('button', { name: '归档' })).toBeInTheDocument()
  })

  it('names set-aside and unset-aside organize requests clearly', () => {
    const { rerender } = render(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_set_aside',
          details: { type: 'organize', change: { type: 'setAside' }, count: 2, subjects: ['航班确认单', '酒店订单'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const parkCard = screen.getByRole('group', { name: '暂放这些邮件？' })
    expect(parkCard).toHaveTextContent('2 封邮件')
    expect(parkCard).toHaveTextContent('航班确认单')
    expect(screen.getByRole('button', { name: '暂放' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_set_aside',
          details: { type: 'organize', change: { type: 'unsetAside' }, count: 1, subjects: ['航班确认单'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    expect(screen.getByRole('group', { name: '将这些暂放邮件移回收件箱？' })).toHaveTextContent('航班确认单')
    expect(screen.getByRole('button', { name: '移回收件箱' })).toBeInTheDocument()
  })

  it('describes a draft change from the host data', () => {
    render(<ConfirmCard request={{ action: 'userDraft', tool: 'draft_update', details: { type: 'draft', subject: '计划', origin: 'user', change: { type: 'update', fields: ['subject', 'bodyHtml'] } } }} status="waiting" onRespond={vi.fn()} />)
    expect(screen.getByRole('group', { name: '修改这份草稿？' })).toHaveTextContent('修改主题、正文')
  })

  it('discloses explicit recipients on draft creation or reply overrides', () => {
    render(
      <ConfirmCard
        request={{
          action: 'aiDraft',
          tool: 'draft_reply',
          details: {
            type: 'draft',
            subject: 'Fwd: 合同',
            origin: 'ai',
            change: { type: 'create' },
            to: ['legal@example.com'],
            cc: ['boss@example.com'],
          },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const card = screen.getByRole('group', { name: '新建这份草稿？' })
    expect(card).toHaveTextContent('Fwd: 合同')
    expect(card).toHaveTextContent('legal@example.com')
    expect(card).toHaveTextContent('boss@example.com')
  })

  it('answers yes or no once, and gives the focus back', async () => {
    const respond = vi.fn()
    const answered = vi.fn()
    render(<ConfirmCard request={SEND} status="waiting" onRespond={respond} onAnswered={answered} />)
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(respond).toHaveBeenCalledWith(true)
    expect(answered).toHaveBeenCalledTimes(1)
    respond.mockClear()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(respond).toHaveBeenCalledWith(false)
  })

  it('does not take the focus from the field the user is typing in', () => {
    render(<textarea aria-label="field" autoFocus />)
    expect(screen.getByLabelText('field')).toHaveFocus()
    render(<ConfirmCard request={SEND} status="waiting" onRespond={vi.fn()} />)
    expect(screen.getByLabelText('field')).toHaveFocus()
  })

  it('folds to one line once answered', () => {
    const { rerender } = render(<ConfirmCard request={SEND} status="waiting" onRespond={vi.fn()} />)
    rerender(<ConfirmCard request={SEND} status="approved" onRespond={vi.fn()} />)
    expect(screen.getByRole('status')).toHaveTextContent('已同意 · 发送已排队')
    // The details are still in the page for the fold to animate, but unreachable.
    expect(screen.getByRole('button', { name: '取消', hidden: true }).closest('[inert]')).not.toBeNull()
    rerender(<ConfirmCard request={SEND} status="denied" onRespond={vi.fn()} />)
    expect(screen.getByRole('status')).toHaveTextContent('已取消')
    rerender(<ConfirmCard request={SEND} status="closed" onRespond={vi.fn()} />)
    expect(screen.getByRole('status')).toHaveTextContent('已取消')
  })

  it('renders rule confirmation with preview, amber warnings, and unchecked-by-default runRuleNow option', async () => {
    const ruleRequest: ConfirmationRequest = {
      action: 'rule',
      tool: 'rules_upsert',
      details: {
        type: 'rule',
        change: 'create',
        ruleName: '自动归档账单',
        matchMode: 'all',
        conditions: [{ field: 'subject', op: 'contains', values: ['账单'] }],
        actions: {
          tagNames: ['财务'],
          newTagNames: ['云服务', '账单'],
          skipInbox: true,
          markRead: false,
          markStarred: false,
          muteNotification: true,
          moveToTrash: false,
          categoryId: 'notifications',
          categoryName: 'Notifications',
          stopProcessing: true,
        },
        previewMatched: 3,
        previewActionable: 3,
        previewCapped: false,
        previewSubjects: ['10月云账单', '11月云账单'],
        canRunNow: true,
        warnings: ['skipInbox', 'muteNotification', 'globalAffectsExcludedAccounts'],
      },
    }
    const respond = vi.fn()
    render(<ConfirmCard request={ruleRequest} status="waiting" onRespond={respond} />)
    const card = screen.getByRole('group', { name: '新建这条收信规则？' })
    expect(card).toHaveTextContent('自动归档账单')
    expect(card).toHaveTextContent('#云服务、#账单')
    expect(card).toHaveTextContent('分类：通知')
    expect(card).toHaveTextContent('将匹配当前收件箱中的 3 封邮件')
    expect(card).toHaveTextContent('10月云账单')
    expect(card).toHaveTextContent('命中邮件将跳过收件箱，直接本机归档')
    expect(card).toHaveTextContent('全局规则在保存或变更后也会影响未对 AI 开放的账号后续收信')

    // Checkbox is unchecked by default; approving without checking forwards plain `true`.
    const runNowCheckbox = screen.getByRole('checkbox', { name: '同时对当前收件箱匹配的 3 封邮件立即执行' })
    expect(runNowCheckbox).not.toBeChecked()
    await userEvent.click(screen.getByRole('button', { name: '新建规则' }))
    expect(respond).toHaveBeenLastCalledWith(true)

    // Checking the box and approving forwards `{ runRuleNow: true }`.
    await userEvent.click(runNowCheckbox)
    expect(runNowCheckbox).toBeChecked()
    await userEvent.click(screen.getByRole('button', { name: '新建规则' }))
    expect(respond).toHaveBeenLastCalledWith(true, { runRuleNow: true })
  })

  it('renders saved rule outcome line', () => {
    render(<ConfirmOutcomeLine outcome={{ callId: 'c1', tool: 'rules_upsert', action: 'rule', outcome: 'approved', at: 0 }} />)
    expect(screen.getByText('已同意 · 规则已处理')).toBeInTheDocument()
  })

  it('renders snooze, watchReply, dismissReminders, and actionItemStatus organize confirmations', async () => {
    const snoozeUntil = '2027-01-04T01:00:00.000Z'
    const { rerender } = render(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_snooze',
          details: { type: 'organize', change: { type: 'snooze', until: snoozeUntil }, count: 2, subjects: ['周会材料'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const snoozeCard = screen.getByRole('group', { name: '延后处理这些邮件？' })
    expect(snoozeCard).toHaveTextContent('2 封邮件')
    expect(snoozeCard).toHaveTextContent('周会材料')
    expect(snoozeCard).toHaveTextContent('提醒时间')
    expect(snoozeCard).toHaveTextContent(formatFullTime(snoozeUntil))
    expect(screen.getByRole('button', { name: '延后' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_snooze',
          details: { type: 'organize', change: { type: 'snooze', until: null }, count: 1, subjects: ['周会材料'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    expect(screen.getByRole('group', { name: '取消这些邮件的延后提醒？' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '取消延后' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_watch_reply',
          details: { type: 'organize', change: { type: 'watchReply', dueAt: '2027-01-06T01:00:00.000Z' }, count: 1, subjects: ['年度报价单'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const watchCard = screen.getByRole('group', { name: '为这些已发邮件设置等待回复提醒？' })
    expect(watchCard).toHaveTextContent('提醒时间')
    expect(watchCard).toHaveTextContent(formatFullTime('2027-01-06T01:00:00.000Z'))
    expect(screen.getByRole('button', { name: '设置提醒' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_watch_reply',
          details: { type: 'organize', change: { type: 'watchReply', dueAt: null }, count: 1, subjects: ['年度报价单'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    expect(screen.getByRole('group', { name: '取消这些邮件的等待回复提醒？' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '取消提醒' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'reminders_dismiss',
          details: { type: 'organize', change: { type: 'dismissReminders' }, count: 3, subjects: ['周会材料', '年度报价单'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const dismissCard = screen.getByRole('group', { name: '消除这些提醒？' })
    expect(dismissCard).toHaveTextContent('提醒')
    expect(dismissCard).toHaveTextContent('3 条提醒')
    expect(screen.getByRole('button', { name: '消除提醒' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'action_item_set_status',
          details: { type: 'organize', change: { type: 'actionItemStatus', status: 'added', itemCount: 2 }, count: 1, subjects: ['项目评审邀请'] },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const statusCard = screen.getByRole('group', { name: '更新这些日程或待办的本机状态？' })
    expect(statusCard).toHaveTextContent('不写入外部系统日历')
    expect(statusCard).toHaveTextContent('已处理 / 已添加')
    expect(screen.getByRole('button', { name: '更新状态' })).toBeInTheDocument()

    await i18n.changeLanguage('en')
    try {
      rerender(
        <ConfirmCard
          request={{
            action: 'organize',
            tool: 'reminders_dismiss',
            details: { type: 'organize', change: { type: 'dismissReminders' }, count: 1, subjects: ['Weekly sync'] },
          }}
          status="waiting"
          onRespond={vi.fn()}
        />,
      )
      const enDismiss = screen.getByRole('group', { name: 'Dismiss these reminders?' })
      expect(enDismiss).toHaveTextContent('Reminders')
      expect(enDismiss).toHaveTextContent('1 reminder')

      rerender(
        <ConfirmCard
          request={{
            action: 'organize',
            tool: 'action_item_set_status',
            details: { type: 'organize', change: { type: 'actionItemStatus', status: 'added', itemCount: 1 }, count: 1, subjects: ['Review invite'] },
          }}
          status="waiting"
          onRespond={vi.fn()}
        />,
      )
      expect(screen.getByRole('group', { name: 'Update local tracking status for these items?' })).toHaveTextContent(
        'Mark 1 item as "Added / Done" (MailX local status only; does not write to external calendars)',
      )
    } finally {
      await i18n.changeLanguage('zh-CN')
    }
  })

  it('renders move, saveToLocal, and folderCreate confirmations with remote warning', async () => {
    const { rerender } = render(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_move',
          details: {
            type: 'organize',
            change: {
              type: 'move',
              accountName: '工作邮箱',
              accountAddress: 'me@example.com',
              sourceFolder: 'INBOX',
              targetFolder: 'Projects / Q4',
            },
            count: 2,
            subjects: ['项目进度', '报价确认'],
          },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const moveCard = screen.getByRole('group', { name: '移动这些邮件？' })
    expect(moveCard).toHaveTextContent('工作邮箱 <me@example.com>')
    expect(moveCard).toHaveTextContent('2 封邮件')
    expect(moveCard).toHaveTextContent('INBOX → Projects / Q4')
    expect(screen.getByRole('button', { name: '移动' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_save_to_local',
          details: {
            type: 'organize',
            change: { type: 'saveToLocal', targetFolder: 'Receipts / 2027' },
            count: 1,
            subjects: ['报销发票'],
          },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const saveCard = screen.getByRole('group', { name: '将这些邮件备份复制到本地文件夹？' })
    expect(saveCard).toHaveTextContent('本地文件夹 / Receipts / 2027')
    expect(saveCard).toHaveTextContent('保留原文件夹中的源邮件')
    expect(screen.getByRole('button', { name: '复制到本地' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_folder_create',
          details: {
            type: 'organize',
            change: {
              type: 'createFolder',
              accountName: '工作邮箱',
              accountAddress: 'me@example.com',
              parentFolder: 'Projects',
              folderName: '2027',
              isLocal: false,
            },
            count: 0,
            subjects: [],
          },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const createRemote = screen.getByRole('group', { name: '新建这个文件夹？' })
    expect(createRemote).toHaveTextContent('工作邮箱 <me@example.com>')
    expect(createRemote).toHaveTextContent('Projects')
    expect(createRemote).toHaveTextContent('2027')
    expect(createRemote).toHaveTextContent('将在邮件服务器上直接创建文件夹，创建后无法在对话中撤销')
    expect(createRemote).not.toHaveTextContent('0 封邮件')
    expect(screen.getByRole('button', { name: '新建文件夹' })).toBeInTheDocument()

    rerender(
      <ConfirmCard
        request={{
          action: 'organize',
          tool: 'mail_folder_create',
          details: {
            type: 'organize',
            change: {
              type: 'createFolder',
              accountAddress: '',
              folderName: 'Invoices',
              isLocal: true,
            },
            count: 0,
            subjects: [],
          },
        }}
        status="waiting"
        onRespond={vi.fn()}
      />,
    )
    const createLocal = screen.getByRole('group', { name: '新建这个文件夹？' })
    expect(createLocal).toHaveTextContent('本地文件夹')
    expect(createLocal).not.toHaveTextContent('将在邮件服务器上直接创建文件夹')
  })
})
