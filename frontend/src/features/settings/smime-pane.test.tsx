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

describe('S/MIME certificate manager', () => {
  it('imports a public recipient certificate without requiring a private key', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([])
    client.importSmimeCertificate.mockResolvedValue(certificate)
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await user.click(await screen.findByLabelText('证书格式'))
    await user.click(screen.getByRole('option', { name: 'DER' }))
    // Format changes clear the file, so choose the file after the format.
    await user.upload(screen.getByLabelText('证书或 PFX/P12 文件'), new File(['certificate'], 'recipient.der'))
    await user.click(screen.getByRole('button', { name: '导入证书' }))
    await waitFor(() => expect(client.importSmimeCertificate).toHaveBeenCalledWith({ source: expect.objectContaining({ format: 'der', trustCa: false }) }))
    // A public recipient certificate omits the private-key field entirely (Option<String> + #[ts(optional)]).
    expect(client.importSmimeCertificate.mock.calls[0]?.[0]?.source).not.toHaveProperty('privateKeyBase64')
  })

  it('requires confirmation before deleting a private identity', async () => {
    const client = testClient([exampleAccount()])
    client.smimeState.mockResolvedValue([certificate])
    const user = userEvent.setup()
    render(<SmimePane client={client} />)
    await user.click(await screen.findByRole('button', { name: '删除证书' }))
    expect(client.deleteSmimeCertificate).not.toHaveBeenCalled()
    expect(screen.getByText(/删除此证书及本地私钥/)).toBeInTheDocument()
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: '删除证书' }))
    await waitFor(() => expect(client.deleteSmimeCertificate).toHaveBeenCalledWith('cert-1', true))
  })
})
