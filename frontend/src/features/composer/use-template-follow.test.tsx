import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Draft, SenderIdentity, Template, TemplateVariable, TemplatesState } from '@/generated/accounts'
import { Composer } from './composer'
import { untouchedFingerprint } from './draft-html'
import { TEMPLATE_FOLLOW_DELAY_MS, templateToFollow } from './use-template-follow'

// The real editing engine is covered by mail-body-editor and composer-rich-text tests.
vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown> }) {
      useImperativeHandle(editorRef, () => ({ focus: () => undefined, getSelection: () => null, setSelection: () => undefined, insertInlineImages: vi.fn(), dropTargetAt: () => null }), [])
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const work = exampleAccount()
const home = exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人邮箱', emailAddress: 'me@home.example', color: '#16a34a' })

function template(id: string, name: string, bodyHtml: string, variables: TemplateVariable[] = []): Template {
  return { id, name, subject: '', to: [], cc: [], bcc: [], bodyHtml, bodyText: bodyHtml.replace(/<[^>]+>/g, ''), images: [], attachments: [], variables, createdAt: 't', updatedAt: 't' }
}

const weekly = template('11111111-1111-4111-8111-111111111111', '周报', '<p>本周完成：</p>')
const family = template('22222222-2222-4222-8222-222222222222', '家信', '<p>见字如面</p>')
const greeting = template('33333333-3333-4333-8333-333333333333', '问候', '<p><span data-mailx-var="recipientName">收件人姓名</span>，您好</p>', ['recipientName'])
const signed = template('44444444-4444-4444-8444-444444444444', '落款', '<p><span data-mailx-var="myEmail">我的邮箱</span></p>', ['myEmail'])
const templates = [weekly, family, greeting, signed]

/** Work uses 周报 for new mail (the global default), home uses 家信. */
const state: TemplatesState = {
  templates,
  defaults: [{ kind: 'new', templateId: weekly.id }],
  accountDefaults: [{ accountId: home.id, kind: 'new', selection: { mode: 'specific', templateId: family.id } }],
}

function draft(overrides: Partial<Draft> = {}): Draft {
  const base: Draft = {
    id: DRAFT_ID, accountId: work.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '',
    bodyText: '', bodyHtml: weekly.bodyHtml, inReplyTo: null, references: null, templateId: weekly.id, untouchedFingerprint: null,
    createdAt: 't', updatedAt: 't', revision: 1, attachments: [], ...overrides,
  }
  return { ...base, untouchedFingerprint: overrides.untouchedFingerprint ?? untouchedFingerprint(base.subject, base.bodyHtml) }
}

function setup(
  initial: Draft = draft(),
  accounts: Account[] = [work, home],
  client = testClient(accounts),
  identities?: SenderIdentity[],
) {
  let current = initial
  client.listTemplates.mockResolvedValue(state)
  if (identities) client.listIdentities.mockResolvedValue(identities)
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = {
      ...current, accountId: request.accountId ?? current.accountId, senderAddress: request.senderAddress ?? null,
      to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, revision: current.revision + 1,
    }
    return structuredClone(current)
  })
  client.applyDraftTemplate.mockImplementation(async ({ templateId }) => {
    const picked = templates.find((item) => item.id === templateId) ?? null
    const name = current.to[0]?.name ?? current.to[0]?.address ?? ''
    const bodyHtml = (picked?.bodyHtml ?? '<p></p>').replace(/<span data-mailx-var="recipientName">[^<]*<\/span>/, name)
    current = { ...current, bodyHtml, revision: current.revision + 1, templateId: picked?.id ?? null, untouchedFingerprint: untouchedFingerprint(current.subject, bodyHtml) }
    return structuredClone(current)
  })
  render(<Composer client={client} draftId={DRAFT_ID} accounts={accounts} onSent={vi.fn()} onDiscarded={vi.fn()} />)
  return { client }
}

const body = () => screen.findByRole<HTMLTextAreaElement>('textbox', { name: '正文' })

async function pickSender(name: RegExp) {
  await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
  await userEvent.click((await screen.findAllByRole('option')).find((option) => name.test(option.textContent ?? ''))!)
}

async function addRecipient(address: string) {
  await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), address)
  await userEvent.click(screen.getByRole('textbox', { name: '主题' }))
}

describe('templateToFollow', () => {
  const at = (overrides: Partial<{ accountId: string; templateId: string | null; bodyHtml: string }> = {}) => ({
    accountId: work.id, kind: 'new' as const, templateId: weekly.id, bodyHtml: weekly.bodyHtml, ...overrides,
  })

  it('takes the new sender\'s default, or clears it when the sender uses none', () => {
    expect(templateToFollow(state, at({ accountId: home.id }), { sender: true, to: false })).toBe(family.id)
    const none: TemplatesState = { ...state, accountDefaults: [{ accountId: home.id, kind: 'new', selection: { mode: 'none' } }] }
    expect(templateToFollow(none, at({ accountId: home.id }), { sender: true, to: false })).toBeNull()
  })

  it('applies the same template again only when the change alters a value it shows', () => {
    expect(templateToFollow(state, at(), { sender: true, to: true })).toBeUndefined()
    const mine: TemplatesState = { ...state, defaults: [{ kind: 'new', templateId: signed.id }] }
    expect(templateToFollow(mine, at({ templateId: signed.id }), { sender: true, to: false })).toBe(signed.id)
    expect(templateToFollow(mine, at({ templateId: signed.id }), { sender: false, to: true })).toBeUndefined()
    expect(templateToFollow(state, at({ templateId: greeting.id, bodyHtml: '<p>张三，您好</p>' }), { sender: false, to: true })).toBe(greeting.id)
  })

  it('leaves recipient variables still waiting to the next save', () => {
    expect(templateToFollow(state, at({ templateId: greeting.id, bodyHtml: greeting.bodyHtml }), { sender: false, to: true })).toBeUndefined()
  })

  it('leaves the draft alone when the default template is gone', () => {
    const gone: TemplatesState = { ...state, templates: [weekly] }
    expect(templateToFollow(gone, at({ accountId: home.id }), { sender: true, to: false })).toBeUndefined()
  })
})

describe('the template follows an untouched draft', () => {
  it('switches to the new sender\'s template at once', async () => {
    const { client } = setup()
    await body()
    await pickSender(/me@home\.example/)
    // A sender is one pick: no wait for changes to settle as with recipients.
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith(expect.objectContaining({ templateId: family.id })), { timeout: TEMPLATE_FOLLOW_DELAY_MS / 2 })
    // The sender was saved first, so the core fills values for the new address.
    expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: home.id }))
    await waitFor(async () => expect((await body()).value).toBe(family.bodyHtml))
    expect(screen.getByRole('button', { name: '当前模板：家信' })).toBeInTheDocument()
  })

  it('follows right after the signature that switches with the sender', async () => {
    const workSignature = '<div data-mailx-signature="sig-work"><p>工作签名</p></div>'
    const client = testClient([work, home])
    client.listSignatures.mockResolvedValue({
      signatures: [{ id: 'sig-work', name: '工作', bodyHtml: '<p>工作签名</p>', bodyText: '工作签名', editorMode: 'visual', images: [], isDefault: true, createdAt: 't', updatedAt: 't' }],
      accountDefaults: [{ accountId: home.id, selection: { mode: 'none' } }],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })
    const order: string[] = []
    let finish: (() => void) | undefined
    const { client: used } = setup(draft({ bodyHtml: weekly.bodyHtml + workSignature }), [work, home], client)
    used.applyDraftSignature.mockImplementation(async () => {
      order.push('signature:start')
      await new Promise<void>((resolve) => { finish = resolve })
      order.push('signature:end')
      return draft({ accountId: home.id, bodyHtml: weekly.bodyHtml, revision: 3 })
    })
    used.applyDraftTemplate.mockImplementation(async ({ templateId }) => {
      order.push(`template:${templateId}`)
      return draft({ accountId: home.id, bodyHtml: family.bodyHtml, templateId, revision: 4 })
    })
    await body()
    await pickSender(/me@home\.example/)
    await waitFor(() => expect(order).toEqual(['signature:start']))
    finish?.()
    await waitFor(() => expect(order).toEqual(['signature:start', 'signature:end', `template:${family.id}`]), { timeout: TEMPLATE_FOLLOW_DELAY_MS / 2 })
  })

  it('uses the address its own template when the sender changes', async () => {
    const primary: SenderIdentity = {
      id: null, accountId: work.id, address: work.emailAddress, senderName: work.senderName ?? null, replyTo: null,
      signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, smtp: null, sentFolder: null, template: [], bcc: [], isWildcard: false, hidden: false, isPrimary: true, isDefault: true,
    }
    const sales: SenderIdentity = {
      ...primary, id: 'id-sales', address: 'sales@example.com', isPrimary: false, isDefault: false,
      template: [{ kind: 'new', selection: { mode: 'specific', templateId: family.id } }],
    }
    const { client } = setup(draft(), [work], undefined, [primary, sales])
    await body()
    await pickSender(/sales@example\.com/)
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith(
      expect.objectContaining({ templateId: family.id })), { timeout: TEMPLATE_FOLLOW_DELAY_MS / 2 })
    await waitFor(async () => expect((await body()).value).toBe(family.bodyHtml))
  })

  it('keeps what the user wrote when the sender changes', async () => {
    const { client } = setup()
    await userEvent.type(await body(), '我写的')
    await pickSender(/me@home\.example/)
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: home.id })), { timeout: 3000 })
    // Sender changes schedule follow at 0 ms and autosave already waited AUTOSAVE_DELAY_MS.
    await new Promise((resolve) => setTimeout(resolve, 60))
    expect(client.applyDraftTemplate).not.toHaveBeenCalled()
    expect((await body()).value).toContain('我写的')
  })

  it('treats coloring template text as a user edit so switching sender does not overwrite it', async () => {
    const { client } = setup()
    const editorBox = await body()
    const colored = '<p><span data-color="red">本周完成：</span></p>'
    await userEvent.clear(editorBox)
    await userEvent.type(editorBox, colored)
    await pickSender(/me@home\.example/)
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: home.id })), { timeout: 3000 })
    await new Promise((resolve) => setTimeout(resolve, 60))
    expect(client.applyDraftTemplate).not.toHaveBeenCalled()
    expect((await body()).value).toBe(colored)
  })

  it('fills recipient names again when To changes', async () => {
    const filled = '<p>张三，您好</p>'
    const { client } = setup(draft({ templateId: greeting.id, bodyHtml: filled, to: [{ name: '张三', address: 'z@x.cn' }] }))
    await body()
    await addRecipient('li@x.cn')
    await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledWith(expect.objectContaining({ templateId: greeting.id })), { timeout: 3000 })
  })

  it('does not apply again for recipients when the template shows none', async () => {
    const { client } = setup()
    await body()
    await addRecipient('li@x.cn')
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ to: [expect.objectContaining({ address: 'li@x.cn' })] })), { timeout: 3000 })
    // Recipient follow shares AUTOSAVE_DELAY_MS with the autosave that already fired above.
    await new Promise((resolve) => setTimeout(resolve, 80))
    expect(client.applyDraftTemplate).not.toHaveBeenCalled()
  })
})
