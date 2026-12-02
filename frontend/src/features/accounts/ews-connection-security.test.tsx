import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { CertificateDetails, ConnectionInput } from '@/generated/accounts'
import { EwsConnectionForm } from './ews-connection-form'
import { testClient } from './test-fixtures'

const props = () => ({ submitLabel: '下一步', submittingLabel: '保存中…', onBusyChange: vi.fn(), onDirtyChange: vi.fn(), onSubmit: vi.fn() })
const verificationId = 'cccccccc-cccc-4ccc-8ccc-cccccccccccc'
const unused = { status: 'verified', stage: 'complete', code: null } as const
const sha256 = 'ab'.repeat(32)
const certificate: CertificateDetails = {
  problem: 'untrustedIssuer', subject: 'CN=mail.corp.example', issuer: 'CN=mail.corp.example', names: ['mail.corp.example'],
  notBefore: '', notAfter: '', selfSigned: true, sha256,
}

function fill(url: string) {
  fireEvent.change(screen.getByLabelText('邮箱地址'), { target: { value: 'alice@corp.example' } })
  fireEvent.change(screen.getByLabelText('Exchange 服务器 URL'), { target: { value: url } })
  fireEvent.change(screen.getByLabelText('登录名'), { target: { value: 'CORP\\alice' } })
  fireEvent.change(screen.getByLabelText('Exchange 密码'), { target: { value: 'synthetic-secret' } })
}

function ewsOf(call: unknown[]) {
  const connection = call[0] as ConnectionInput
  if (!('ews' in connection)) throw new Error('expected Exchange')
  return connection.ews
}

describe('self-hosted Exchange connection security', () => {
  it('asks before using a plain http address and keeps the choice for that address', async () => {
    const client = testClient()
    client.verifyDraftConnection.mockResolvedValue({ verificationId, imap: unused, smtp: unused, ews: unused })
    render(<EwsConnectionForm {...props()} account={null} client={client} />)
    await userEvent.click(screen.getByRole('button', { name: '手动填写服务器 URL' }))
    fill('http://mail.corp.example/EWS/Exchange.asmx')
    expect(screen.getByText('未加密：这是 http 地址，密码验证过程和邮件以明文传输。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确定不加密 Exchange 连接？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    expect(client.verifyDraftConnection).not.toHaveBeenCalled()

    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '不加密' }))
    await waitFor(() => expect(client.verifyDraftConnection).toHaveBeenCalledTimes(1))
    expect(ewsOf(client.verifyDraftConnection.mock.calls[0]).url).toBe('http://mail.corp.example/EWS/Exchange.asmx')

    // Confirmed once for this address: no second dialog.
    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await waitFor(() => expect(client.verifyDraftConnection).toHaveBeenCalledTimes(2))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
  })

  it('trusts a refused certificate and checks again with it', async () => {
    const client = testClient()
    client.verifyDraftConnection
      .mockResolvedValueOnce({ verificationId, imap: unused, smtp: unused, ews: { status: 'failed', stage: 'tls', code: 'certificate', certificate } })
      .mockResolvedValueOnce({ verificationId, imap: unused, smtp: unused, ews: unused })
    render(<EwsConnectionForm {...props()} account={null} client={client} />)
    await userEvent.click(screen.getByRole('button', { name: '手动填写服务器 URL' }))
    fill('https://mail.corp.example/EWS/Exchange.asmx')
    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))
    await userEvent.click(await screen.findByRole('button', { name: '查看证书' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '信任此证书' }))
    await waitFor(() => expect(client.verifyDraftConnection).toHaveBeenCalledTimes(2))
    expect(ewsOf(client.verifyDraftConnection.mock.calls[1]).trustedCertificate).toBe(sha256)
    expect(await screen.findByText(/已信任这台服务器的证书/)).toBeInTheDocument()

    // A different address does not inherit the trust.
    fireEvent.change(screen.getByLabelText('Exchange 服务器 URL'), { target: { value: 'https://other.corp.example/EWS/Exchange.asmx' } })
    expect(screen.queryByText(/已信任这台服务器的证书/)).not.toBeInTheDocument()
  })
})
