import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { AttachmentSummary, EmailDetail, OpenPgpDecryptedMessage, OpenPgpMessageResult } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { MailxClientError } from '@/lib/mailx-client'
import { EmailView } from '../email-view'
import { looksOpenPgp } from './use-openpgp-message'

const panelFailure = vi.hoisted(() => ({ fail: false }))
vi.mock('./openpgp-panel', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./openpgp-panel')>()
  return {
    ...actual,
    DecryptedBody: (props: Parameters<typeof actual.DecryptedBody>[0]) => {
      if (panelFailure.fail) throw new Error('panel bug')
      return actual.DecryptedBody(props)
    },
  }
})

const PGP_MIME_PARTS: AttachmentSummary[] = [
  { id: 'pgp:1', filename: '', mimeType: 'application/pgp-encrypted', size: 10, isInline: false },
  { id: 'pgp:2', filename: 'encrypted.asc', mimeType: 'application/octet-stream', size: 900, isInline: true },
]

const SIGNATURE_PARTS: AttachmentSummary[] = [
  { id: 'sig:2', filename: 'OpenPGP_signature.asc', mimeType: 'application/pgp-signature', size: 600, isInline: false },
]

function email(overrides: Partial<EmailDetail> = {}): EmailDetail {
  const account = exampleAccount()
  return {
    summary: {
      senderGroup: null,
      id: 'pgp', accountId: account.id, folderId: 'inbox', subject: '...',
      from: { name: 'Lin', address: 'lin@example.com' }, receivedAt: '2026-12-08T00:00:00Z',
      isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: true, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
    },
    to: [], cc: [], replyTo: [], receivedAs: null, bodyFailure: null,
    attachments: PGP_MIME_PARTS,
    body: { text: null, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    ...overrides,
  }
}

const decrypted: OpenPgpDecryptedMessage = {
  encryption: 'pgpMime',
  decryptedWith: 'A'.repeat(40),
  subject: 'Quarterly numbers',
  text: 'The secret plan is ready.',
  hasHtml: false,
  hasUnencryptedText: false,
  truncated: false,
  attachments: [{ index: 3, fileName: 'notes.txt', mimeType: 'text/plain', size: 15 }],
  signature: { kind: 'verified', fingerprint: 'B'.repeat(40), signer: 'Lin <lin@example.com>', keyStatus: 'valid', signerAddresses: ['lin@example.com'], matchesSender: true },
}

function setup(message: EmailDetail, result?: OpenPgpMessageResult | Error) {
  const client = testClient([exampleAccount()])
  if (result instanceof Error) client.decryptOpenPgpMessage.mockRejectedValue(result)
  else if (result) client.decryptOpenPgpMessage.mockResolvedValue(result)
  render(<TooltipProvider><EmailView client={client} email={message} providerId={null} loading={false} error={null} downloading={false}
    onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
  return client
}

describe('looking for encrypted mail', () => {
  it('recognizes PGP/MIME parts and inline blocks only', () => {
    expect(looksOpenPgp(email())).toBe('encrypted')
    expect(looksOpenPgp(email({ attachments: [], body: { text: 'Hi\n-----BEGIN PGP MESSAGE-----\nhQEM', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }))).toBe('encrypted')
    expect(looksOpenPgp(email({ attachments: SIGNATURE_PARTS }))).toBe('signed')
    expect(looksOpenPgp(email({ attachments: [], body: { text: '-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }))).toBe('signed')
    expect(looksOpenPgp(email({ attachments: [], body: { text: 'Just text', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }))).toBeNull()
    // Not downloaded yet: nothing to decrypt.
    expect(looksOpenPgp(email({ body: null }))).toBeNull()
  })

  it('never asks the core about ordinary mail', async () => {
    const client = setup(email({ attachments: [], body: { text: 'Just text', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }))
    expect(await screen.findByText('Just text')).toBeInTheDocument()
    expect(client.decryptOpenPgpMessage).not.toHaveBeenCalled()
  })
})

describe('reading a signed message', () => {
  const signedBody = { text: 'Signed hello', hasHtml: false, truncated: false, remoteImagesBlocked: 0 }

  it('shows the signature above the original body', async () => {
    const client = setup(email({ attachments: SIGNATURE_PARTS, body: signedBody }), { status: 'signed', signature: decrypted.signature })
    const status = await screen.findByRole('region', { name: 'OpenPGP' })
    expect(status).toHaveTextContent('由 Lin <lin@example.com> 签名')
    expect(status).not.toHaveTextContent('已解密')
    expect(screen.getByText('Signed hello')).toBeInTheDocument()
    expect(client.decryptOpenPgpMessage).toHaveBeenCalledWith('pgp')
  })

  it('warns about a signature that does not match', async () => {
    setup(email({ attachments: SIGNATURE_PARTS, body: signedBody }), { status: 'signed', signature: { kind: 'invalid', fingerprint: null } })
    expect(await screen.findByRole('region', { name: 'OpenPGP' })).toHaveTextContent('签名不匹配，邮件可能已被改动。')
    expect(screen.getByText('Signed hello')).toBeInTheDocument()
  })

  it('keeps the body when the check fails', async () => {
    setup(email({ attachments: SIGNATURE_PARTS, body: signedBody }), new MailxClientError({ code: 'internal', message: 'x', field: null }))
    expect(await screen.findByRole('alert')).toHaveTextContent('无法检查这封邮件的签名')
    expect(screen.getByText('Signed hello')).toBeInTheDocument()
  })
})

describe('reading an encrypted message', () => {
  it('shows the decrypted text, protected subject, signer and attachments', async () => {
    const client = setup(email(), { status: 'decrypted', message: decrypted })
    expect(await screen.findByText('The secret plan is ready.')).toBeInTheDocument()
    expect(client.decryptOpenPgpMessage).toHaveBeenCalledWith('pgp')
    expect(screen.getByRole('heading', { name: 'Quarterly numbers' })).toBeInTheDocument()
    const status = screen.getByRole('region', { name: 'OpenPGP' })
    expect(status).toHaveTextContent('已解密')
    expect(status).toHaveTextContent('由 Lin <lin@example.com> 签名')
    // The encrypted container is not offered as an attachment.
    expect(screen.queryByText('encrypted.asc')).not.toBeInTheDocument()
    const files = screen.getByRole('region', { name: '附件' })
    expect(within(files).getByText('notes.txt')).toBeInTheDocument()
    expect(within(files).queryByRole('button', { name: /ZIP/ })).not.toBeInTheDocument()
    await userEvent.click(within(files).getByRole('button', { name: '保存附件 notes.txt' }))
    await waitFor(() => expect(client.saveOpenPgpAttachment).toHaveBeenCalledWith('pgp', 3, { prompt: true }))
    // A decrypted attachment opens with the system default program too.
    await userEvent.click(within(files).getByRole('button', { name: '打开附件 notes.txt' }))
    await waitFor(() => expect(client.openOpenPgpAttachment).toHaveBeenCalledWith('pgp', 3, { confirm: false }))
  })

  it('says when text around an inline block was not encrypted', async () => {
    setup(email({ attachments: [], body: { text: 'Note\n-----BEGIN PGP MESSAGE-----\nhQEM', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }),
      { status: 'decrypted', message: { ...decrypted, encryption: 'inline', attachments: [], hasUnencryptedText: true } })
    expect(await screen.findByText('The secret plan is ready.')).toBeInTheDocument()
    expect(screen.getByText('这封邮件中还有未加密的文字，这里没有显示。')).toBeInTheDocument()
    // The unprotected text does not appear under the decrypted status.
    expect(screen.queryByText(/^Note/)).not.toBeInTheDocument()
  })

  it('shows decrypted HTML in the isolated body view', async () => {
    const client = setup(email(), { status: 'decrypted', message: { ...decrypted, hasHtml: true } })
    await waitFor(() => expect(client.prepareOpenPgpBody).toHaveBeenCalledWith('pgp'))
    expect(await screen.findByTestId('openpgp-decrypted-html')).toBeInTheDocument()
    // Never the ordinary (encrypted) body or the text version alongside it.
    expect(client.prepareBody).not.toHaveBeenCalled()
    expect(screen.queryByText('The secret plan is ready.')).not.toBeInTheDocument()
  })

  it('falls back to the decrypted text when the HTML cannot be prepared', async () => {
    const client = testClient([exampleAccount()])
    client.decryptOpenPgpMessage.mockResolvedValue({ status: 'decrypted', message: { ...decrypted, hasHtml: true } })
    client.prepareOpenPgpBody.mockRejectedValue(new MailxClientError({ code: 'notFound', message: 'x', field: null }))
    render(<TooltipProvider><EmailView client={client} email={email()} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(await screen.findByText('The secret plan is ready.')).toBeInTheDocument()
  })

  it('warns when the signing key is not the sender', async () => {
    setup(email(), {
      status: 'decrypted',
      message: { ...decrypted, signature: { ...decrypted.signature, kind: 'verified', signer: 'Mallory <m@evil.example>', fingerprint: 'C'.repeat(40), keyStatus: 'valid', signerAddresses: ['m@evil.example'], matchesSender: false } },
    })
    expect(await screen.findByRole('region', { name: 'OpenPGP' })).toHaveTextContent('由 Mallory <m@evil.example> 签名，但这不是发件人的地址（lin@example.com）')
  })

  it('says which key is missing and keeps the original readable', async () => {
    setup(email({ attachments: [], body: { text: 'Note\n-----BEGIN PGP MESSAGE-----\nhQEM', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }),
      { status: 'noSecretKey', encryption: 'inline', recipientKeyIds: ['63FEB8B762D130CE'] })
    expect(await screen.findByText('这封邮件使用 OpenPGP 加密，但你的密钥都无法解密。')).toBeInTheDocument()
    expect(screen.getByText('加密给：63FEB8B762D130CE')).toBeInTheDocument()
    expect(screen.getByText(/BEGIN PGP MESSAGE/)).toBeInTheDocument()
  })

  it('offers a retry when decryption fails', async () => {
    const client = setup(email(), new MailxClientError({ code: 'openPgpDecryptFailed', message: 'x', field: null }))
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('无法解密这封邮件')
    expect(alert).toHaveTextContent('无法解密这封邮件，它可能已损坏或使用了不支持的格式。')
    client.decryptOpenPgpMessage.mockResolvedValue({ status: 'decrypted', message: decrypted })
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(await screen.findByText('The secret plan is ready.')).toBeInTheDocument()
  })

  it('falls back to the original message when the panel breaks', async () => {
    panelFailure.fail = true
    try {
      const client = setup(email({ attachments: PGP_MIME_PARTS, body: { text: 'Original body', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }),
        { status: 'decrypted', message: decrypted })
      // The original shows while decrypting, and again once the panel fails.
      await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('openPgp'))
      expect(screen.getByText('Original body')).toBeInTheDocument()
      expect(screen.getByRole('heading', { name: 'Quarterly numbers' })).toBeInTheDocument()
    } finally {
      panelFailure.fail = false
    }
  })
})
