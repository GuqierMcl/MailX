import { act, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { FailureBoundary } from '@/components/failure-boundary'
import { testClient } from '@/features/accounts/test-fixtures'
import { useSettingsRequests } from '@/features/settings/settings-requests'
import type { E2eeSyncChanged, E2eeSyncPhase, E2eeSyncStatus } from '@/generated/accounts'
import { withTitleBar } from '@/test/title-bar'
import { E2eeSyncTitleIcon } from './e2ee-sync-title-icon'

function makeStatus(
  phase: E2eeSyncPhase,
  overrides: Partial<E2eeSyncStatus> = {},
): E2eeSyncStatus {
  return {
    phase,
    autoSync: true,
    categories: { accounts: true, contacts: true, secrets: false, composeAssets: true, organize: true, preferences: true, openpgp: true, networkRoutes: false, offlineCache: false },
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
    accountsNeedingOauthIds: [],
    accountsNeedingSecurityConfirmation: [],
    skippedAttachmentsCount: 0,
    ...overrides,
  }
}

describe('E2eeSyncTitleIcon', () => {
  it('stays hidden when unconfigured, idle, debouncing, or locked with autoSync off', async () => {
    const cases: E2eeSyncStatus[] = [
      makeStatus('unconfigured'),
      makeStatus('idle', { autoSync: true }),
      makeStatus('idle', { autoSync: false }),
      makeStatus('debouncing'),
      makeStatus('locked', { autoSync: false }),
    ]
    for (const status of cases) {
      const client = testClient()
      client.e2eeSyncStatus.mockResolvedValue(status)
      const { unmount } = render(withTitleBar(<E2eeSyncTitleIcon client={client} />))
      await waitFor(() => expect(client.e2eeSyncStatus).toHaveBeenCalled())
      expect(screen.queryByTestId('e2ee-sync-title-icon')).not.toBeInTheDocument()
      unmount()
    }
  })

  it('shows a borderless cloud sync icon during active sync, holds for min dwell, and fades out', async () => {
    vi.useFakeTimers()
    try {
      const client = testClient()
      client.e2eeSyncStatus.mockResolvedValue(makeStatus('idle'))
      let push: (changed: E2eeSyncChanged) => void = () => undefined
      client.onE2eeSync.mockImplementation((listener) => {
        push = listener
        return () => undefined
      })

      render(withTitleBar(<E2eeSyncTitleIcon client={client} />))
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0)
      })
      expect(screen.queryByTestId('e2ee-sync-title-icon')).not.toBeInTheDocument()

      await act(async () => {
        push({ status: makeStatus('syncing'), appliedRecords: 0 })
        await vi.advanceTimersByTimeAsync(0)
      })
      const btn = screen.getByTestId('e2ee-sync-title-icon')
      expect(btn).toHaveAttribute('data-sync-state', 'syncing')
      // Borderless ghost button — no cyan pill fill background.
      expect(btn.className).not.toContain('bg-cyan')
      expect(screen.queryByTestId('e2ee-sync-status-dot')).not.toBeInTheDocument()

      // Finish sync after 100ms -> stays visible until >= 700ms min dwell completes.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100)
        push({ status: makeStatus('idle'), appliedRecords: 1 })
        await vi.advanceTimersByTimeAsync(0)
      })
      expect(screen.getByTestId('e2ee-sync-title-icon')).toHaveAttribute('data-sync-state', 'syncing')

      // After min dwell (600ms more) + exit transition (160ms), icon unmounts cleanly.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600)
      })
      expect(screen.queryByRole('button', { name: '正在加密同步配置…' })).not.toBeInTheDocument()

      await act(async () => {
        await vi.advanceTimersByTimeAsync(170)
      })
      expect(screen.queryByTestId('e2ee-sync-title-icon')).not.toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })

  it('shows semantic corner dot on error or locked-with-autoSync and opens syncBackup settings on click', async () => {
    const requested = vi.fn()
    function Listener() {
      useSettingsRequests(requested)
      return null
    }

    const errorClient = testClient()
    errorClient.e2eeSyncStatus.mockResolvedValue(
      makeStatus('error', { lastError: { code: 'syncNetwork', message: 'timeout', field: null } }),
    )
    const { unmount } = render(withTitleBar(<><Listener /><E2eeSyncTitleIcon client={errorClient} /></>))
    const errBtn = await screen.findByTestId('e2ee-sync-title-icon')
    expect(errBtn).toHaveAttribute('data-sync-state', 'error')
    expect(screen.getByTestId('e2ee-sync-status-dot')).toHaveClass('bg-destructive')
    await userEvent.click(errBtn)
    expect(requested).toHaveBeenCalledWith({ section: 'syncBackup' })
    unmount()

    const lockedClient = testClient()
    lockedClient.e2eeSyncStatus.mockResolvedValue(makeStatus('locked', { autoSync: true }))
    render(withTitleBar(<E2eeSyncTitleIcon client={lockedClient} />))
    const lockedBtn = await screen.findByTestId('e2ee-sync-title-icon')
    expect(lockedBtn).toHaveAttribute('data-sync-state', 'locked')
    expect(screen.getByTestId('e2ee-sync-status-dot')).toHaveClass('bg-amber-500')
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
