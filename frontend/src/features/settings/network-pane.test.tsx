import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { E2eeSyncStatus } from '@/generated/accounts'
import { NetworkPane } from './network-pane'

async function choose(trigger: string | RegExp, option: string) {
  await userEvent.click(await screen.findByRole('combobox', { name: trigger }))
  await userEvent.click(await screen.findByRole('option', { name: option }))
}

function configuredSyncStatus(overrides: Partial<E2eeSyncStatus> = {}): E2eeSyncStatus {
  return {
    phase: 'idle',
    autoSync: true,
    categories: {
      accounts: true,
      secrets: false,
      composeAssets: true,
      organize: true,
      preferences: true,
      networkRoutes: false,
    },
    backend: {
      kind: 'webdav',
      url: 'https://dav.example.com',
      remotePath: 'mailx/mailx-sync.v1.json',
      username: 'alice',
      credentialConfigured: true,
      allowInsecureHttp: false,
      trustedCertificate: null,
    },
    route: { kind: 'inherit' },
    routePasswordConfigured: false,
    deviceId: 'dev_test0001',
    vaultId: 'vault-1',
    remoteAppVersion: '0.9.2',
    remoteUpdatedByDevice: 'dev_test0001',
    pendingChanges: 0,
    lastSyncAt: null,
    lastError: null,
    accountsNeedingOauth: [],
    accountsNeedingSecurityConfirmation: [],
    skippedAttachmentsCount: 0,
    ...overrides,
  }
}

describe('NetworkPane', () => {
  it('renders flat cards without an Advanced disclosure and switches default route modes', async () => {
    const client = testClient([exampleAccount({ route: { kind: 'inherit' } })])
    render(<NetworkPane client={client} />)

    expect(await screen.findByText('应用默认网络路由')).toBeInTheDocument()
    expect(screen.getByText('各功能网络路由')).toBeInTheDocument()
    expect(screen.getByText('跨设备同步')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^高级/ })).not.toBeInTheDocument()

    // Switch default route from system -> direct
    await choose('默认连接方式', '保持直连')
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({
      network: { route: { kind: 'direct' } },
    }))

    // Switch to custom proxy: waits for valid host & port, then saves proxy + password + imageProxyDns
    await choose('默认连接方式', '自定义代理')
    const host = await screen.findByLabelText('代理地址')
    const port = screen.getByLabelText('端口')
    await userEvent.type(host, '127.0.0.1')
    await userEvent.type(port, '7890')
    await userEvent.tab()
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      network: {
        route: {
          kind: 'custom',
          proxyKind: 'socks5',
          host: '127.0.0.1',
          port: 7890,
          username: '',
          imageProxyDns: false,
        },
      },
    }))

    await userEvent.click(screen.getByRole('switch', { name: '通过此代理加载远程图片' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      network: {
        route: {
          kind: 'custom',
          proxyKind: 'socks5',
          host: '127.0.0.1',
          port: 7890,
          username: '',
          imageProxyDns: true,
        },
      },
    }))

    await userEvent.type(screen.getByLabelText('用户名'), 'alice')
    await userEvent.tab()
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      network: {
        route: expect.objectContaining({ kind: 'custom', username: 'alice' }),
      },
    }))

    await userEvent.type(screen.getByLabelText('密码'), 'secret-pw')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(client.setNetworkProxyPassword).toHaveBeenCalledExactlyOnceWith('secret-pw')
    expect(await screen.findByText('已保存')).toBeInTheDocument()
    expect(document.body.innerHTML).not.toContain('secret-pw')

    await userEvent.click(screen.getByRole('button', { name: '移除' }))
    expect(client.removeNetworkProxyPassword).toHaveBeenCalledOnce()
  })

  it('aggregates translation, AI, account management and sync-backup navigation', async () => {
    const client = testClient([
      exampleAccount({ id: '11111111-1111-4111-8111-111111111111', route: { kind: 'inherit' } }),
      exampleAccount({ id: '22222222-2222-4222-8222-222222222222', route: { kind: 'direct' } }),
    ])
    const onNavigate = vi.fn()
    const onOpenAccounts = vi.fn()
    render(<NetworkPane client={client} onNavigate={onNavigate} onOpenAccounts={onOpenAccounts} />)

    expect(await screen.findByText(/1 个使用应用默认，1 个单独覆盖/)).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '管理账号路由…' }))
    expect(onOpenAccounts).toHaveBeenCalledOnce()

    await userEvent.click(screen.getByRole('button', { name: '前往同步与备份…' }))
    expect(onNavigate).toHaveBeenCalledExactlyOnceWith('syncBackup')

    // Change translation route to direct
    await choose('邮件翻译', '保持直连')
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({
      translation: expect.objectContaining({ route: { kind: 'direct' } }),
    })))

    // Change AI route to direct
    await choose('AI 服务', '保持直连')
    await waitFor(() => expect(client.aiSetRoute).toHaveBeenCalledWith({ kind: 'direct' }))
  })

  it('toggles cross-device network route sync while preserving the configured backend', async () => {
    const client = testClient()
    const initial = configuredSyncStatus()
    client.e2eeSyncStatus.mockResolvedValue(initial)
    client.e2eeSyncSaveConfig.mockImplementation(async (input) => ({
      ...initial,
      categories: input.categories,
    }))
    render(<NetworkPane client={client} />)

    const toggle = await screen.findByRole('switch', { name: '网络与代理设置（默认关闭）' })
    expect(toggle).toBeEnabled()
    expect(toggle).toHaveAttribute('aria-checked', 'false')

    await userEvent.click(toggle)
    await waitFor(() => expect(client.e2eeSyncSaveConfig).toHaveBeenCalledWith({
      autoSync: true,
      categories: { ...initial.categories, networkRoutes: true },
      backend: {
        kind: 'webdav',
        url: 'https://dav.example.com',
        remotePath: 'mailx/mailx-sync.v1.json',
        username: 'alice',
        password: { action: 'keep' },
        allowInsecureHttp: false,
        trustedCertificate: null,
      },
      route: { kind: 'inherit' },
      routePassword: { action: 'keep' },
    }))
  })
})
