import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { SmimeCertificateInfo } from '@/generated/accounts'
import { SmimePane } from './smime-pane'

vi.mock('@/components/ui/toast', () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), close: vi.fn() } }))

const certificate: SmimeCertificateInfo = {
  id: 'cert-1', name: 'Lin', fingerprintSha256: 'A'.repeat(64), subject: 'CN=Lin', issuer: 'CN=CA',
  notBefore: '2026-01-01T00:00:00Z', notAfter: '2027-01-01T00:00:00Z', emailAddresses: ['lin@example.com'],
  hasPrivateKey: true, trustCa: false, canSign: true, canEncrypt: true, importedAt: '2026-12-01T00:00:00Z',
}

async function expandSmime() {
  await userEvent.click(await screen.findByRole('button', { name: /S\/MIME 证书管理/ }))
}

describe('S/MIME certificate manager', () => {
  it('starts collapsed and expands on demand', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([])
    render(<SmimePane client={client} />)
    const trigger = await screen.findByRole('button', { name: /S\/MIME 证书管理/ })
    expect(trigger).toHaveAttribute('aria-expanded', 'false')
    expect(screen.queryByLabelText('证书或密钥文件')).not.toBeInTheDocument()
    await userEvent.click(trigger)
    expect(trigger).toHaveAttribute('aria-expanded', 'true')
    expect(screen.getByLabelText('证书或密钥文件')).toBeInTheDocument()
  })

  it('auto-detects a public recipient certificate without requiring a private key', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([])
    client.importSmimeCertificate.mockResolvedValue(certificate)
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await expandSmime()
    expect(screen.queryByLabelText('证书格式')).not.toBeInTheDocument()
    await user.upload(await screen.findByLabelText('证书或密钥文件'), new File(['certificate'], 'recipient.der'))
    expect(screen.getByText('已识别：DER 证书/密钥')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '导入证书' }))
    await waitFor(() => expect(client.importSmimeCertificate).toHaveBeenCalledWith({ source: expect.objectContaining({ trustCa: false }) }))
    const source = client.importSmimeCertificate.mock.calls[0]?.[0]?.source
    expect(source).not.toHaveProperty('format')
    expect(source).not.toHaveProperty('privateKeyBase64')
  })

  it('imports public certificates from a P7S signature without key or password fields', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([])
    client.importSmimeCertificate.mockResolvedValue(certificate)
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await expandSmime()
    await user.upload(await screen.findByLabelText('证书或密钥文件'), new File(['pkcs7'], 'message.p7s'))
    expect(screen.getByText('已识别：P7S/P7B/P7C，将提取公开证书')).toBeInTheDocument()
    expect(screen.queryByLabelText('私钥（可选，用于签名/解密）')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('证书密码（PFX/P12 或加密私钥）')).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '导入证书' }))
    await waitFor(() => expect(client.importSmimeCertificate).toHaveBeenCalled())
    const source = client.importSmimeCertificate.mock.calls[0]?.[0]?.source
    expect(source).not.toHaveProperty('format')
    expect(source).not.toHaveProperty('privateKeyBase64')
    expect(source?.password).toBeNull()
  })

  it('asks for a password after selecting a PFX/P12 file', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([])
    client.importSmimeCertificate.mockResolvedValue(certificate)
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await expandSmime()
    await user.upload(await screen.findByLabelText('证书或密钥文件'), new File(['pkcs12'], 'identity.p12'))
    expect(screen.getByText('已识别：PFX/P12，请输入导出密码')).toBeInTheDocument()
    expect(screen.queryByLabelText('私钥（可选，用于签名/解密）')).not.toBeInTheDocument()
    expect(screen.getByLabelText('证书密码（PFX/P12 或加密私钥）')).toBeInTheDocument()
  })

  it('does not offer encrypted P7M messages in the certificate picker', async () => {
    const client = testClient([exampleAccount()])
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await expandSmime()
    const input = await screen.findByLabelText('证书或密钥文件')
    expect(input).toHaveAttribute('accept', expect.not.stringContaining('.p7m'))
    await user.upload(input, new File(['pkcs7'], 'message.p7s'))
    expect(screen.getByText('已识别：P7S/P7B/P7C，将提取公开证书')).toBeInTheDocument()
  })

  it('marks imported expired certificates clearly', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([{ ...certificate, notAfter: '2020-01-01T00:00:00Z', canSign: false, canEncrypt: false }])
    render(<SmimePane client={client} />)
    await expandSmime()
    expect(await screen.findByText('已过期')).toBeInTheDocument()
  })

  it('requires confirmation before deleting a private identity', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([certificate])
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await expandSmime()
    await user.click(await screen.findByRole('button', { name: '删除证书' }))
    expect(client.deleteSmimeCertificate).not.toHaveBeenCalled()
    expect(screen.getByText(/删除此证书及本地私钥/)).toBeInTheDocument()
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: '删除证书' }))
    await waitFor(() => expect(client.deleteSmimeCertificate).toHaveBeenCalledWith('cert-1', true))
  })
})
