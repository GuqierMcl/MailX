import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { createMockClient } from '@/lib/mock-client'
import { OnboardingBackupImportDialog } from './onboarding-backup-import-dialog'
import {
  clearPendingWebPostSetupOnboarding,
  hasPendingWebPostSetupOnboarding,
  isOnboardingCompleted,
  markOnboardingCompleted,
  setPendingWebPostSetupOnboarding,
} from './onboarding-storage'

describe('onboarding storage scoping and .mailxbak restore dialog', () => {
  afterEach(() => {
    localStorage.clear()
    sessionStorage.clear()
    vi.restoreAllMocks()
  })

  it('isolates onboarding completion and post-setup handoff by instance', () => {
    const first = '11223344-5566-4788-9900-aabbccddeeff'
    const second = '22334455-6677-4899-aabb-ccddeeff0011'
    expect(isOnboardingCompleted(first)).toBe(false)
    expect(isOnboardingCompleted(second)).toBe(false)

    markOnboardingCompleted(first)
    expect(isOnboardingCompleted(first)).toBe(true)
    expect(isOnboardingCompleted(second)).toBe(false)
    expect(isOnboardingCompleted()).toBe(false)

    expect(hasPendingWebPostSetupOnboarding(first)).toBe(false)
    setPendingWebPostSetupOnboarding(first)
    expect(hasPendingWebPostSetupOnboarding(second)).toBe(false)
    expect(hasPendingWebPostSetupOnboarding(null)).toBe(false)
    clearPendingWebPostSetupOnboarding(second)
    expect(hasPendingWebPostSetupOnboarding(first)).toBe(true)
    // Non-destructive read remains true across StrictMode re-renders until cleared.
    expect(hasPendingWebPostSetupOnboarding(first)).toBe(true)
    clearPendingWebPostSetupOnboarding(first)
    expect(hasPendingWebPostSetupOnboarding(first)).toBe(false)
  })

  it('picks, unlocks/previews, and restores a .mailxbak backup inside onboarding', async () => {
    const client = createMockClient()
    vi.spyOn(client, 'e2eeBackupPick').mockResolvedValue({
      backupToken: 'tok-bak-1',
      fileName: 'desktop-export.mailxbak',
      sizeBytes: 4096,
    })
    const previewSpy = vi.spyOn(client, 'e2eeBackupPreview').mockResolvedValue({
      vaultId: 'vault-1',
      remoteAccountCount: 2,
      remoteSignatureCount: 1,
      remoteTemplateCount: 3,
      remoteTagCount: 4,
      remoteRuleCount: 2,
      remoteContactCount: 0,
      remoteOpenpgpKeyCount: 0,
      hasRemotePreferences: true,
      hasRemoteSecrets: true,
      sourceKind: 'manualBackup',
      formatVersion: 2,
      appVersion: '0.9.6',
      updatedAtMs: 1_700_000_000_000,
      updatedByDevice: 'Desktop Mac',
      passthroughRecordCount: 0,
      duplicateAccountEmails: [],
      staleDeviceWarning: false,
    })
    const importSpy = vi.spyOn(client, 'e2eeBackupImport').mockResolvedValue({
      appliedRecords: 12,
      accountsNeedingOauth: [],
      accountsNeedingOauthIds: [],
      accountsNeedingSecurityConfirmation: [],
    })

    const onOpenChange = vi.fn()
    const onImported = vi.fn()

    render(
      <OnboardingBackupImportDialog
        client={client}
        open
        onOpenChange={onOpenChange}
        onImported={onImported}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: /选择备份文件|Choose file/i }))
    expect(await screen.findByText('desktop-export.mailxbak')).toBeInTheDocument()

    await userEvent.type(screen.getByLabelText(/同步密码|Sync passphrase/i), 'my-secret-pass')
    await userEvent.click(screen.getByRole('button', { name: /解密并预览|Unlock & preview/i }))

    expect(await screen.findByTestId('onboarding-backup-preview')).toBeInTheDocument()
    expect(previewSpy).toHaveBeenCalledWith({
      backupToken: 'tok-bak-1',
      passphrase: 'my-secret-pass',
    })

    await userEvent.click(screen.getByRole('button', { name: /确认恢复|Restore backup/i }))
    await waitFor(() => {
      expect(importSpy).toHaveBeenCalledWith({
        backupToken: 'tok-bak-1',
        passphrase: 'my-secret-pass',
        strategy: 'merge',
      })
    })
    expect(onImported).toHaveBeenCalledTimes(1)
    expect(onOpenChange).toHaveBeenCalledWith(false)
  })
})
