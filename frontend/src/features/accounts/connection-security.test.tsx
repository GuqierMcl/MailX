import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { fireEvent } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import type { MailxClient } from '@/lib/mailx-client'
import type { CertificateDetails, ConnectionInput } from '@/generated/accounts'
import { AddAccountDialog } from './add-account-dialog'
import { changeDraftServer, initialDraft } from './account-draft'
import { GENERIC_PROVIDER } from './providers'
import { testClient } from './test-fixtures'

type Report = Awaited<ReturnType<MailxClient['verifyDraftConnection']>>
const verificationId = 'cccccccc-cccc-4ccc-8ccc-cccccccccccc'
const verified = { status: 'verified', stage: 'complete', code: null } as const
const sha256 = 'ab'.repeat(32)
const certificate: CertificateDetails = {
  problem: 'nameMismatch',
  subject: 'CN=*.example.com',
  issuer: 'CN=Example CA',
  names: ['*.example.com', 'example.com'],
  notBefore: '2026-07-01T00:00:00+00:00',
  notAfter: '2027-01-15T23:59:59+00:00',
  selfSigned: false,
  sha256,
}

async function openGenericForm(client: MailxClient) {
  render(<AddAccountDialog client={client} accounts={[]} onClose={vi.fn()} onCreated={vi.fn()} open />)
  await userEvent.click(screen.getByRole('radio', { name: GENERIC_PROVIDER.name }))
  await userEvent.click(screen.getByRole('button', { name: '下一步' }))
  fireEvent.change(screen.getByLabelText('邮箱地址'), { target: { value: 'lin@corp.example.com' } })
  fireEvent.change(screen.getByLabelText('IMAP 主机'), { target: { value: 'imap.corp.example.com' } })
  fireEvent.change(screen.getByLabelText('SMTP 主机'), { target: { value: 'smtp.corp.example.com' } })
  fireEvent.change(screen.getByLabelText('收发密码'), { target: { value: 'synthetic-password' } })
}

function imapOf(client: MailxClient, call: number) {
  const connection = vi.mocked(client.verifyDraftConnection).mock.calls[call][0] as ConnectionInput
  if (!('imap' in connection)) throw new Error('expected IMAP/SMTP')
  return connection.imap
}

describe('choosing no encryption', () => {
  it('needs an explicit confirmation and keeps the previous choice otherwise', async () => {
    const client = testClient()
    vi.mocked(client.verifyDraftConnection).mockResolvedValue({ verificationId, imap: verified, smtp: verified } satisfies Report)
    await openGenericForm(client)
    const security = screen.getByRole('combobox', { name: 'IMAP 连接安全' })

    await userEvent.click(security)
    await userEvent.click(await screen.findByRole('option', { name: '不加密' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确定不加密 IMAP 连接？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(security).toHaveTextContent('TLS')
    expect(screen.queryByText('未加密：密码和邮件以明文传输。')).not.toBeInTheDocument()

    await userEvent.click(security)
    await userEvent.click(await screen.findByRole('option', { name: '不加密' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '不加密' }))
    expect(security).toHaveTextContent('不加密')
    expect(screen.getByText('未加密：密码和邮件以明文传输。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await waitFor(() => expect(client.verifyDraftConnection).toHaveBeenCalledTimes(1))
    expect(imapOf(client, 0).tls).toBe('none')
  })
})

describe('a refused server certificate', () => {
  it('is shown in a dialog and, once trusted, checked again with only that certificate', async () => {
    const client = testClient()
    const verify = vi.mocked(client.verifyDraftConnection)
      .mockResolvedValueOnce({ verificationId, imap: { status: 'failed', stage: 'tls', code: 'certificate', certificate }, smtp: verified })
      .mockResolvedValueOnce({ verificationId, imap: verified, smtp: verified })
    await openGenericForm(client)

    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await userEvent.click(await screen.findByRole('button', { name: '查看证书' }))
    const dialog = await screen.findByRole('alertdialog', { name: '服务器证书无法验证' })
    expect(within(dialog).getByText('这张证书不是签发给 imap.corp.example.com 的。')).toBeInTheDocument()
    expect(within(dialog).getByText('若这是第三方托管的企业邮箱，也可以把服务器地址改为下方“适用地址”匹配的服务商主机名。')).toBeInTheDocument()
    expect(within(dialog).getByText('*.example.com, example.com')).toBeInTheDocument()
    expect(within(dialog).getByText(/^AB:AB:AB/)).toBeInTheDocument()
    expect(imapOf(client, 0).trustedCertificate).toBeUndefined()

    await userEvent.click(within(dialog).getByRole('button', { name: '信任此证书' }))
    await waitFor(() => expect(verify).toHaveBeenCalledTimes(2))
    expect(imapOf(client, 1).trustedCertificate).toBe(sha256)
    expect(await screen.findByText(/已信任这台服务器的证书（指纹 AB:AB:AB:AB:AB:AB:AB:AB…）/)).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '不再信任' }))
    expect(screen.queryByText(/已信任这台服务器的证书/)).not.toBeInTheDocument()
  })

  it('needs an explicit acknowledgement for a revoked certificate', async () => {
    const client = testClient()
    const verify = vi.mocked(client.verifyDraftConnection)
      .mockResolvedValueOnce({ verificationId, imap: { status: 'failed', stage: 'tls', code: 'certificate', certificate: { ...certificate, problem: 'revoked' } }, smtp: verified })
      .mockResolvedValueOnce({ verificationId, imap: verified, smtp: verified })
    await openGenericForm(client)
    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await userEvent.click(await screen.findByRole('button', { name: '查看证书' }))
    const dialog = await screen.findByRole('alertdialog', { name: '这张证书有严重问题' })
    expect(within(dialog).getByText('这张证书已被签发机构吊销。')).toBeInTheDocument()
    expect(within(dialog).queryByText(/适用地址/)).toBeInTheDocument()
    expect(within(dialog).queryByText(/第三方托管的企业邮箱/)).not.toBeInTheDocument()
    const trust = within(dialog).getByRole('button', { name: '信任此证书' })
    expect(trust).toBeDisabled()
    await userEvent.click(within(dialog).getByRole('checkbox'))
    expect(trust).toBeEnabled()
    await userEvent.click(trust)
    await waitFor(() => expect(verify).toHaveBeenCalledTimes(2))
    expect(imapOf(client, 1).trustedCertificate).toBe(sha256)
  })

  it('omits the hosted-mailbox hint when a name-mismatched certificate is self-signed or lists no names', async () => {
    for (const variant of [
      { ...certificate, selfSigned: true },
      { ...certificate, names: [] },
    ]) {
      const client = testClient()
      vi.mocked(client.verifyDraftConnection).mockResolvedValueOnce({
        verificationId,
        imap: { status: 'failed', stage: 'tls', code: 'certificate', certificate: variant },
        smtp: verified,
      })
      const view = render(<AddAccountDialog client={client} accounts={[]} onClose={vi.fn()} onCreated={vi.fn()} open />)
      await userEvent.click(screen.getByRole('radio', { name: GENERIC_PROVIDER.name }))
      await userEvent.click(screen.getByRole('button', { name: '下一步' }))
      fireEvent.change(screen.getByLabelText('邮箱地址'), { target: { value: 'lin@corp.example.com' } })
      fireEvent.change(screen.getByLabelText('IMAP 主机'), { target: { value: 'imap.corp.example.com' } })
      fireEvent.change(screen.getByLabelText('SMTP 主机'), { target: { value: 'smtp.corp.example.com' } })
      fireEvent.change(screen.getByLabelText('收发密码'), { target: { value: 'synthetic-password' } })
      await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
      await userEvent.click(await screen.findByRole('button', { name: '查看证书' }))
      const dialog = await screen.findByRole('alertdialog', { name: '服务器证书无法验证' })
      expect(within(dialog).getByText('这张证书不是签发给 imap.corp.example.com 的。')).toBeInTheDocument()
      expect(within(dialog).queryByText(/第三方托管的企业邮箱/)).not.toBeInTheDocument()
      view.unmount()
    }
  })

  it('advises retrying later instead of trusting an expired certificate on public mail providers', async () => {
    const client = testClient()
    vi.mocked(client.verifyDraftConnection).mockResolvedValueOnce({
      verificationId,
      imap: { status: 'failed', stage: 'tls', code: 'certificate', certificate: { ...certificate, problem: 'expired' } },
      smtp: verified,
    })
    await openGenericForm(client)
    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await userEvent.click(await screen.findByRole('button', { name: '查看证书' }))
    const dialog = await screen.findByRole('alertdialog', { name: '服务器证书无法验证' })
    expect(within(dialog).getByText('这张证书已过期。')).toBeInTheDocument()
    expect(within(dialog).getByText(/正在轮换更新证书/)).toBeInTheDocument()
  })

  it('stops being trusted when the server address, port or security changes', () => {
    const draft = changeDraftServer(initialDraft(null), 'imap', 'trustedCertificate', sha256)
    expect(draft.imap.trustedCertificate).toBe(sha256)
    expect(changeDraftServer(draft, 'imap', 'username', 'lin').imap.trustedCertificate).toBe(sha256)
    expect(changeDraftServer(draft, 'imap', 'host', 'imap.other.example').imap.trustedCertificate).toBeUndefined()
    expect(changeDraftServer(draft, 'imap', 'port', '994').imap.trustedCertificate).toBeUndefined()
    expect(changeDraftServer(draft, 'imap', 'tls', 'startTls').imap.trustedCertificate).toBeUndefined()
  })
})
