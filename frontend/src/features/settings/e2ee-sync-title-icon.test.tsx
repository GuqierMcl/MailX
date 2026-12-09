import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { FailureBoundary } from '@/components/failure-boundary'
import { testClient } from '@/features/accounts/test-fixtures'
import { useSettingsRequests } from '@/features/settings/settings-requests'
import type { E2eeSyncChanged, E2eeSyncPhase, E2eeSyncStatus } from '@/generated/accounts'
import { withTitleBar } from '@/test/title-bar'
import { E2eeSyncTitleIcon } from './e2ee-sync-title-icon'

function makeStatus(phase: E2eeSyncPhase): E2eeSyncStatus {
  return {
    phase,
    autoSync: true,
    categories: { accounts: true, secrets: false, composeAssets: true, organize: true, preferences: true },
    backend: phase === 'unconfigured' ? null : {
      kind: 'webdav',
      url: 'https://dav.example.com',
      remotePath: 'mailx/mailx-sync.v1.json',
      username: 'alice',
      credentialConfigured: true,
      allowInsecureHttp: false,
      trustedCertificate: null,
    },
    route: { kind: 'direct' },
    routePasswordConfigured: false,
    deviceId: phase === 'unconfigured' ? null : 'dev_test0001',
    vaultId: phase === 'unconfigured' ? null : 'vault-1',
    remoteAppVersion: phase === 'unconfigured' ? null : '0.8.0',
    remoteUpdatedByDevice: phase === 'unconfigured' ? null : 'dev_test0001',
    pendingChanges: 0,
    lastSyncAt: null,
    lastError: null,
    accountsNeedingOauth: [],
    accountsNeedingSecurityConfirmation: [],
    skippedAttachmentsCount: 0,
  }
}

describe('E2eeSyncTitleIcon', () => {
  it('stays hidden when unconfigured, idle, locked, or error', async () => {
    for (const phase of ['unconfigured', 'idle', 'locked', 'debouncing', 'error'] as const) {
      const client = testClient()
      client.e2eeSyncStatus.mockResolvedValue(makeStatus(phase))
      const { unmount } = render(withTitleBar(<E2eeSyncTitleIcon client={client} />))
      await waitFor(() => expect(client.e2eeSyncStatus).toHaveBeenCalled())
      expect(screen.queryByTestId('e2ee-sync-title-icon')).not.toBeInTheDocument()
      unmount()
    }
  })

  it('shows a highlighted spinning icon during active sync and opens syncBackup settings on click', async () => {
    const client = testClient()
    client.e2eeSyncStatus.mockResolvedValue(makeStatus('idle'))
    let push: (changed: E2eeSyncChanged) => void = () => undefined
    client.onE2eeSync.mockImplementation((listener) => {
      push = listener
      return () => undefined
    })

    const requested = vi.fn()
    function Listener() {
      useSettingsRequests(requested)
      return null
    }

    render(withTitleBar(<><Listener /><E2eeSyncTitleIcon client={client} /></>))
    await waitFor(() => expect(client.e2eeSyncStatus).toHaveBeenCalled())
    expect(screen.queryByTestId('e2ee-sync-title-icon')).not.toBeInTheDocument()

    push({ status: makeStatus('syncing'), appliedRecords: 0 })
    const btn = await screen.findByTestId('e2ee-sync-title-icon')
    expect(btn).toHaveClass('text-cyan-600')

    await userEvent.click(btn)
    expect(requested).toHaveBeenCalledWith({ section: 'syncBackup' })
  })

  it('is isolated by FailureBoundary so an unexpected error disappears cleanly without crashing reading', () => {
    const onFailure = vi.fn()
    const Broken = () => {
      throw new Error('sync indicator boom')
    }
    const spy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    render(
      <div>
        <p>mail body stays readable</p>
        <FailureBoundary area="e2eeSync" onFailure={onFailure}>
          <Broken />
        </FailureBoundary>
      </div>,
    )
    spy.mockRestore()
    expect(screen.getByText('mail body stays readable')).toBeInTheDocument()
    expect(onFailure).toHaveBeenCalledWith('e2eeSync')
  })
})
