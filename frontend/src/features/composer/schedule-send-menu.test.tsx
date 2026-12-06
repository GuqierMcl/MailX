import { fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft } from '@/generated/accounts'
import { Composer } from './composer'
import { buildSchedulePresets } from './schedule-presets'
import { ScheduleSendMenu } from './schedule-send-menu'

vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown> }) {
      useImperativeHandle(editorRef, () => ({ focus: () => undefined, getSelection: () => null, setSelection: () => undefined, insertInlineImages: vi.fn(), dropTargetAt: vi.fn(() => null) }), [])
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const account = exampleAccount({ senderName: '林薇' })

function draft(overrides: Partial<Draft> = {}): Draft {
  return {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
    to: [{ name: null, address: 'li@example.org' }], cc: [], bcc: [], subject: '会议纪要',
    bodyText: '内容', bodyHtml: '<p>内容</p>',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null,
    createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 1, attachments: [], ...overrides,
  }
}

function setupComposer(initial: Draft = draft()) {
  const client = testClient([account])
  let current = initial
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: current.revision + 1 }
    return structuredClone(current)
  })
  client.queueSend.mockResolvedValue({} as never)
  const onSent = vi.fn()
  const onDiscarded = vi.fn()
  render(
    <>
      <Toaster />
      <Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={onSent} onDiscarded={onDiscarded} />
    </>,
  )
  return { client, onSent }
}

afterEach(() => vi.useRealTimers())

describe('buildSchedulePresets', () => {
  it('includes later today before 17:00 and drops it at or after 17:00', () => {
    // Wednesday 2026-12-09 10:00
    const morning = buildSchedulePresets(new Date(2026, 11, 9, 10, 0, 0, 0))
    expect(morning.map((p) => p.id)).toEqual(['laterToday', 'tomorrowMorning', 'tomorrowAfternoon', 'nextMondayMorning'])
    expect(morning[0].date.getHours()).toBe(18)
    expect(morning[3].date.getDay()).toBe(1)

    // Wednesday 2026-12-09 17:30
    const evening = buildSchedulePresets(new Date(2026, 11, 9, 17, 30, 0, 0))
    expect(evening.map((p) => p.id)).toEqual(['tomorrowMorning', 'tomorrowAfternoon', 'nextMondayMorning'])
  })

  it('deduplicates tomorrow morning and next monday on Sunday', () => {
    // Sunday 2026-12-06 11:00 -> tomorrow is Monday 2026-12-07; nextMondayMorning advances to 2026-12-14
    const presets = buildSchedulePresets(new Date(2026, 11, 6, 11, 0, 0, 0))
    const tomorrow = presets.find((p) => p.id === 'tomorrowMorning')!
    const nextMonday = presets.find((p) => p.id === 'nextMondayMorning')!
    expect(tomorrow.date.getDate()).toBe(7)
    expect(nextMonday.date.getDate()).toBe(14)
    expect(nextMonday.date.getTime()).toBeGreaterThan(tomorrow.date.getTime())
  })
})

describe('ScheduleSendMenu', () => {
  it('supports custom date/time selection and rejects past times', async () => {
    const onChange = vi.fn()
    render(<ScheduleSendMenu value={null} disabled={false} onChange={onChange} />)

    await userEvent.click(screen.getByRole('button', { name: '定时发送' }))
    expect(screen.getByText('到点时需保持 MailX 运行（可最小化到后台）；若已退出，将在下次打开时发出。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '自定义日期与时间…' }))
    const enabledDays = Array.from(document.querySelectorAll<HTMLButtonElement>('[data-day]:not([disabled])'))
    const todayCell = enabledDays[0]
    const tomorrowCell = enabledDays[1]

    // Pick today at 00:00 -> rejected as past.
    await userEvent.click(todayCell)
    const timeInput = screen.getByLabelText('发送时间')
    fireEvent.change(timeInput, { target: { value: '00:00' } })
    await userEvent.click(screen.getByRole('button', { name: '选定时间' }))
    expect(screen.getByRole('alert')).toHaveTextContent('定时时间已过，请重新选择未来的发送时间。')
    expect(onChange).not.toHaveBeenCalled()

    // Pick tomorrow at 15:30 -> accepted.
    await userEvent.click(tomorrowCell)
    fireEvent.change(timeInput, { target: { value: '15:30' } })
    await userEvent.click(screen.getByRole('button', { name: '选定时间' }))

    expect(onChange).toHaveBeenCalledTimes(1)
    const picked = onChange.mock.calls[0][0] as Date
    expect(picked.getHours()).toBe(15)
    expect(picked.getMinutes()).toBe(30)
    expect(picked.getTime()).toBeGreaterThan(Date.now())
  })

  it('shows clear action when a time is already chosen', async () => {
    const future = new Date(Date.now() + 86_400_000)
    const onChange = vi.fn()
    render(<ScheduleSendMenu value={future} disabled={false} onChange={onChange} />)

    const trigger = screen.getByRole('button', { name: /定时发送：/ })
    await userEvent.click(trigger)
    await userEvent.click(screen.getByRole('button', { name: '清除定时（改为立即发送）' }))
    expect(onChange).toHaveBeenCalledWith(null)
  })
})

describe('Composer scheduled send', () => {
  it('places the schedule button to the right of Signature and submits scheduledAt through two-step confirmation', async () => {
    const { client, onSent } = setupComposer()
    await screen.findByRole('textbox', { name: '正文' })

    const signatureBtn = screen.getByRole('button', { name: '选择签名' })
    const scheduleBtn = screen.getByRole('button', { name: '定时发送' })
    expect(signatureBtn.compareDocumentPosition(scheduleBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()

    await userEvent.click(scheduleBtn)
    await userEvent.click(screen.getByRole('button', { name: /明天上午/ }))

    // Button switches to 定时发送 without sending immediately.
    expect(client.queueSend).not.toHaveBeenCalled()
    const sendBtn = screen.getByRole('button', { name: '定时发送' })
    await userEvent.click(sendBtn)
    await waitFor(() => expect(screen.getByRole('button', { name: '确认定时发送' })).toBeInTheDocument())

    await new Promise((resolve) => setTimeout(resolve, 250))
    await userEvent.click(screen.getByRole('button', { name: '确认定时发送' }))
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith({
      draftId: DRAFT_ID,
      expectedRevision: 1,
      clientMutationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      scheduledAt: expect.stringMatching(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/),
    })
  })

  it('prompts for empty subject when scheduling and reverts cleanly when cleared', async () => {
    const { client, onSent } = setupComposer(draft({ subject: '' }))
    await screen.findByRole('textbox', { name: '正文' })

    await userEvent.click(screen.getByRole('button', { name: '定时发送' }))
    await userEvent.click(screen.getByRole('button', { name: /明天下午/ }))
    await userEvent.click(screen.getByRole('button', { name: '定时发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '无主题，确认定时发送' })).toBeInTheDocument())

    // Clearing the schedule reverts the send button to normal 发送 and omits scheduledAt.
    await userEvent.click(screen.getByRole('button', { name: /定时发送：/ }))
    await userEvent.click(screen.getByRole('button', { name: '清除定时（改为立即发送）' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '发送' })).toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '无主题，确认发送' })).toBeInTheDocument())
    await new Promise((resolve) => setTimeout(resolve, 250))
    await userEvent.click(screen.getByRole('button', { name: '无主题，确认发送' }))
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith({
      draftId: DRAFT_ID,
      expectedRevision: 1,
      clientMutationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
    })
  })
})
