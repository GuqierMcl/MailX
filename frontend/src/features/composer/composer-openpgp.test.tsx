import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft, OpenPgpComposeStatus } from '@/generated/accounts'
import { Composer } from './composer'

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
const account = exampleAccount({ senderName: '林薇' })
const SENDER_KEY = 'A'.repeat(40)

function draft(overrides: Partial<Draft> = {}): Draft {
  return {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
    to: [{ name: null, address: 'li@example.org' }], cc: [], bcc: [], subject: '计划', bodyText: 'hello', bodyHtml: '<p>hello</p>',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 1, attachments: [], ...overrides,
  }
}

function setup(status: Partial<OpenPgpComposeStatus>) {
  const client = testClient([account])
  let current = draft()
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, revision: current.revision + 1 }
    return structuredClone(current)
  })
  client.openPgpComposeStatus.mockResolvedValue({ senderKey: null, encryptByDefault: false, signByDefault: false, recipients: [], ...status })
  client.queueSend.mockResolvedValue({} as never)
  const onSent = vi.fn()
  render(<><Toaster /><Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={onSent} onDiscarded={vi.fn()} controllerRef={{ current: null }} /></>)
  return { client, onSent }
}

async function sendTwice() {
  await userEvent.click(screen.getByRole('button', { name: '发送' }))
  await waitFor(() => expect(screen.getByRole('button', { name: '确认发送' })).toBeInTheDocument())
  await new Promise((resolve) => setTimeout(resolve, 450))
  await userEvent.click(screen.getByRole('button', { name: '确认发送' }))
}

describe('sending with OpenPGP', () => {
  it('offers nothing without a personal key and sends as composed', async () => {
    const { client, onSent } = setup({})
    await screen.findByRole('textbox', { name: '正文' })
    await waitFor(() => expect(client.openPgpComposeStatus).toHaveBeenCalledWith({ accountId: account.id, senderAddress: null, recipients: ['li@example.org'] }))
    expect(screen.queryByRole('button', { name: /OpenPGP/ })).not.toBeInTheDocument()
    await sendTwice()
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend.mock.calls[0][0]).not.toHaveProperty('openpgp')
  })

  it('starts from the address defaults and sends encrypted and signed', async () => {
    const { client, onSent } = setup({
      senderKey: SENDER_KEY, encryptByDefault: true, signByDefault: true,
      recipients: [{ address: 'li@example.org', fingerprint: 'B'.repeat(40) }],
    })
    expect(await screen.findByRole('button', { name: 'OpenPGP：已加密 · 已签名' })).toBeInTheDocument()
    await sendTwice()
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith(expect.objectContaining({ openpgp: { encrypt: true, sign: true } }))
  })

  it('refuses to encrypt to a recipient without a key until encryption is turned off', async () => {
    const { client, onSent } = setup({
      senderKey: SENDER_KEY, encryptByDefault: true,
      recipients: [{ address: 'li@example.org', fingerprint: null }],
    })
    expect(await screen.findByText(/li@example\.org 没有公钥/)).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText('有收件人没有公钥。请关闭加密或添加他们的公钥。')).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()

    await userEvent.click(screen.getByRole('button', { name: '不加密发送' }))
    expect(await screen.findByRole('button', { name: 'OpenPGP：未加密' })).toBeInTheDocument()
    await sendTwice()
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend.mock.calls[0][0]).not.toHaveProperty('openpgp')
  })

  it('signs one message from the menu', async () => {
    const { client, onSent } = setup({ senderKey: SENDER_KEY, recipients: [{ address: 'li@example.org', fingerprint: null }] })
    await userEvent.click(await screen.findByRole('button', { name: 'OpenPGP：未加密' }))
    await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '签名' }))
    expect(await screen.findByRole('button', { name: 'OpenPGP：已签名' })).toBeInTheDocument()
    // Signing alone needs no recipient keys.
    expect(screen.queryByText(/没有公钥/)).not.toBeInTheDocument()
    await sendTwice()
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith(expect.objectContaining({ openpgp: { encrypt: false, sign: true } }))
  })
})

describe('the send check fails closed', () => {
  it('does not send when the OpenPGP status cannot be read', async () => {
    const { client, onSent } = setup({})
    client.openPgpComposeStatus.mockRejectedValue(new Error('storage busy'))
    await screen.findByRole('textbox', { name: '正文' })
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText('无法检查这封邮件的 OpenPGP 密钥，请重新发送。')).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
    expect(onSent).not.toHaveBeenCalled()
  })

  it('keeps encryption on when the personal key is gone, and refuses to send', async () => {
    // The address defaults to encryption, but its key is no longer usable.
    const { client } = setup({ senderKey: null, encryptByDefault: true, recipients: [{ address: 'li@example.org', fingerprint: 'B'.repeat(40) }] })
    expect(await screen.findByRole('button', { name: 'OpenPGP：已加密' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText(/发件地址没有可用的个人密钥/)).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
  })

  it('waits for a slow status instead of sending unprotected', async () => {
    const { client, onSent } = setup({})
    const encrypted: OpenPgpComposeStatus = {
      senderKey: SENDER_KEY, encryptByDefault: true, signByDefault: false,
      recipients: [{ address: 'li@example.org', fingerprint: 'B'.repeat(40) }],
    }
    client.openPgpComposeStatus.mockImplementation(() => new Promise((resolve) => setTimeout(() => resolve(encrypted), 300)))
    await screen.findByRole('textbox', { name: '正文' })
    // Pressed before the first status arrives: nothing goes out unprotected.
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByRole('button', { name: 'OpenPGP：已加密' })).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
    // The protection changed under the first press, so sending asks again.
    await waitFor(() => expect(screen.getByRole('button', { name: '发送' })).toBeEnabled())
    await sendTwice()
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith(expect.objectContaining({ openpgp: { encrypt: true, sign: false } }))
  })
})
