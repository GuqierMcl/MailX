import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft, Template, TemplatesState } from '@/generated/accounts'
import { Composer } from './composer'
import { untouchedFingerprint } from './draft-html'

// The real editing engine is covered by mail-body-editor and composer-rich-text tests.
const focusPendingVariable = vi.hoisted(() => vi.fn(() => true))
vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown> }) {
      useImperativeHandle(editorRef, () => ({ focus: () => undefined, getSelection: () => null, setSelection: () => undefined, insertInlineImages: vi.fn(), dropTargetAt: () => null, focusPendingVariable }), [])
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const account = exampleAccount()

function template(
  id: string,
  name: string,
  bodyHtml: string,
  subject = '',
  recipients: Partial<Pick<Template, 'to' | 'cc' | 'bcc'>> = {},
): Template {
  return {
    id, name, subject, to: recipients.to ?? [], cc: recipients.cc ?? [], bcc: recipients.bcc ?? [],
    bodyHtml, bodyText: bodyHtml.replace(/<[^>]+>/g, ''), images: [], attachments: [], variables: [], createdAt: 't', updatedAt: 't',
  }
}

const weekly = template('11111111-1111-4111-8111-111111111111', '周报', '<p>本周完成：</p>', '周报')
const thanks = template('22222222-2222-4222-8222-222222222222', '致谢', '<p>谢谢！</p>')
const autoCc = template('33333333-3333-4333-8333-333333333333', '自动抄送', '<p>请查收</p>', '汇报', {
  cc: [{ name: '谢总', address: 'xie@corp.test' }],
  bcc: [{ name: null, address: 'audit@corp.test' }],
})
const state: TemplatesState = { templates: [weekly, thanks, autoCc], defaults: [], accountDefaults: [] }

function draft(overrides: Partial<Draft> = {}): Draft {
  const base: Draft = {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '', bodyText: '', bodyHtml: '<p></p>',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: 't', updatedAt: 't', revision: 1, attachments: [], ...overrides,
  }
  return { ...base, untouchedFingerprint: overrides.untouchedFingerprint ?? untouchedFingerprint(base.subject, base.bodyHtml) }
}

function setup(initial: Draft = draft()) {
  const client = testClient([account])
  let current = initial
  client.listTemplates.mockResolvedValue(state)
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, subject: request.subject, bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: current.revision + 1 }
    return structuredClone(current)
  })
  client.applyDraftTemplate.mockImplementation(async ({ templateId }) => {
    const picked = state.templates.find((item) => item.id === templateId) ?? null
    const bodyHtml = picked?.bodyHtml ?? '<p></p>'
    const subject = picked?.subject ?? ''
    const cc = picked?.cc ?? []
    const bcc = picked?.bcc ?? []
    const to = picked?.to ?? []
    const templateRecipients = {
      to: to.map((item) => item.address.toLowerCase()),
      cc: cc.map((item) => item.address.toLowerCase()),
      bcc: bcc.map((item) => item.address.toLowerCase()),
    }
    const recipCount = templateRecipients.to.length + templateRecipients.cc.length + templateRecipients.bcc.length
    current = {
      ...current, to, cc, bcc, subject, bodyHtml, revision: current.revision + 1,
      templateId: picked?.id ?? null,
      templateRecipients: recipCount > 0 ? templateRecipients : undefined,
      untouchedFingerprint: untouchedFingerprint(subject, bodyHtml, 0, recipCount),
    }
    return structuredClone(current)
  })
  client.saveTemplateFromDraft.mockResolvedValue(state)
  const onDiscarded = vi.fn()
  render(
    <>
      <Toaster />
      <Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={onDiscarded} />
    </>,
  )
  return { client, onDiscarded }
}

const body = () => screen.findByRole<HTMLTextAreaElement>('textbox', { name: '正文' })
const openMenu = async () => userEvent.click(await screen.findByRole('button', { name: '选择模板' }))

describe('composer templates', () => {
  it('applies a template straight away while nothing is written', async () => {
    const { client } = setup()
    await body()
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '周报' }))
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 1, templateId: weekly.id }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    expect((await body()).value).toBe('<p>本周完成：</p>')
    expect(screen.getByRole('textbox', { name: '主题' })).toHaveValue('周报')
    expect(screen.getByRole('button', { name: '当前模板：周报' })).toHaveTextContent('周报')
  })

  it('asks before replacing what the user wrote', async () => {
    const { client } = setup()
    await userEvent.type(await body(), '我写的')
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '致谢' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('替换已写的内容？')
    expect(dialog).toHaveTextContent('签名和引用的原文不变')
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    expect(client.applyDraftTemplate).not.toHaveBeenCalled()

    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '致谢' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '替换' }))
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith(expect.objectContaining({ templateId: thanks.id })))
    // Pending typing was saved first, so the command names the saved revision.
    expect(client.updateDraft).toHaveBeenCalled()
  })

  it('treats an untouched template draft as blank when discarding', async () => {
    const { client, onDiscarded } = setup(draft({ subject: '周报', bodyHtml: '<p>本周完成：</p>', templateId: weekly.id }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID))
    expect(onDiscarded).toHaveBeenCalled()
  })

  it('saves what the user wrote as a new template', async () => {
    const { client } = setup()
    await userEvent.type(await body(), '常用回复')
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '存为模板…' }))
    const dialog = await screen.findByRole('dialog', { name: '存为模板' })
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(within(dialog).getByText('请输入模板名称。')).toBeInTheDocument()
    await userEvent.type(within(dialog).getByRole('textbox', { name: '模板名称' }), '常用')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplateFromDraft).toHaveBeenCalledWith({ draftId: DRAFT_ID, name: '常用', includeAttachments: false, includeRecipients: false }))
    expect(client.updateDraft).toHaveBeenCalled()
    expect(await screen.findByText('已存为模板“常用”')).toBeInTheDocument()
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '存为模板' })).not.toBeInTheDocument())
  })

  it('counts a template\'s own files as untouched and tags them in the attachment bar', async () => {
    const file = { id: 'f1', fileName: '周报模板.xlsx', mediaType: 'application/octet-stream', size: 2048, origin: 'user' as const, inline: false, contentId: null, fromTemplate: true }
    const bodyHtml = '<p>本周完成：</p>'
    const { client } = setup(draft({ subject: '周报', bodyHtml, templateId: weekly.id, attachments: [file], untouchedFingerprint: untouchedFingerprint('周报', bodyHtml, 1) }))
    await body()
    expect(screen.getByRole('list', { name: '附件' })).toHaveTextContent('周报模板.xlsx模板')
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID))
  })

  it('reminds about variables still empty before sending and leads to them', async () => {
    const pending = '<p><span data-mailx-var="recipientName" data-fallback="各位">收件人姓名</span>，您好</p>'
    const { client } = setup(draft({ cc: [{ name: null, address: 'li@example.org' }], subject: '周报', bodyHtml: pending }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    const reminder = await screen.findByRole('alert')
    expect(reminder).toHaveTextContent('还有 1 处没填')
    await userEvent.click(within(reminder).getByRole('button', { name: '去填写' }))
    expect(focusPendingVariable).toHaveBeenCalled()
    expect(screen.queryByText('还有 1 处没填')).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await userEvent.click(within(await screen.findByRole('alert')).getByRole('button', { name: '仍要发送' }))
    expect(await screen.findByRole('button', { name: /确认发送/ })).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
  })

  it('offers to keep the draft\'s attachments in a new template', async () => {
    const file = { id: 'f1', fileName: 'report.pdf', mediaType: 'application/pdf', size: 1024, origin: 'user' as const, inline: false, contentId: null, fromTemplate: false }
    const { client } = setup(draft({ bodyHtml: '<p>报告见附件</p>', attachments: [file] }))
    await body()
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '存为模板…' }))
    const dialog = await screen.findByRole('dialog', { name: '存为模板' })
    const keep = within(dialog).getByRole('checkbox', { name: '包括附件（1 个）' })
    expect(keep).toBeChecked()
    await userEvent.type(within(dialog).getByRole('textbox', { name: '模板名称' }), '报告')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplateFromDraft).toHaveBeenCalledWith({ draftId: DRAFT_ID, name: '报告', includeAttachments: true, includeRecipients: false }))
  })

  it('applies preset Cc and Bcc from a template, expands those rows, and treats untouched preset recipients as blank on discard', async () => {
    const { client, onDiscarded } = setup()
    await body()
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '自动抄送' }))
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 1, templateId: autoCc.id }))
    expect(await screen.findByRole('combobox', { name: '抄送' })).toBeInTheDocument()
    expect(screen.getByText('谢总')).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '密送' })).toBeInTheDocument()
    expect(screen.getByText('audit@corp.test')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID))
    expect(onDiscarded).toHaveBeenCalled()
  })

  it('offers an opt-in checkbox (unchecked by default) to include recipients when saving a draft as template', async () => {
    const { client } = setup(draft({
      bodyHtml: '<p>汇报正文</p>',
      cc: [{ name: '谢总', address: 'xie@corp.test' }],
    }))
    await body()
    await openMenu()
    await userEvent.click(await screen.findByRole('menuitem', { name: '存为模板…' }))
    const dialog = await screen.findByRole('dialog', { name: '存为模板' })
    const keepRecips = within(dialog).getByRole('checkbox', { name: '包括收件人、抄送与密送（1 人）' })
    expect(keepRecips).not.toBeChecked()
    await userEvent.click(keepRecips)
    expect(keepRecips).toBeChecked()
    await userEvent.type(within(dialog).getByRole('textbox', { name: '模板名称' }), '带抄送模板')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplateFromDraft).toHaveBeenCalledWith({
      draftId: DRAFT_ID,
      name: '带抄送模板',
      includeAttachments: false,
      includeRecipients: true,
    }))
  })
})
