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
      contacts: true,
      secrets: false,
      composeAssets: true,
      organize: true,
      preferences: true,
      openpgp: true,
      networkRoutes: false,
      offlineCache: false,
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
    accountsNeedingOauthIds: [],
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

    const toggle = await screen.findByRole('switch', { name: '网络与代理路由' })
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

  it('tests the system default route and shows detected system proxy or direct fallback', async () => {
    const client = testClient()
    client.testNetworkRoute.mockResolvedValueOnce({
      ok: true,
      targetHost: 'github.com',
      targetPort: 443,
      checkedSystemProxy: true,
      detectedSystemProxy: { proxyKind: 'httpConnect', host: '127.0.0.1', port: 7890 },
      steps: [
        { step: 'proxyConnect', status: 'passed', durationMs: 2, failure: null, httpStatus: null },
        { step: 'targetConnect', status: 'passed', durationMs: 88, failure: null, httpStatus: null },
      ],
    })
    render(<NetworkPane client={client} />)

    const button = await screen.findByRole('button', { name: '测试连接' })
    await userEvent.click(button)
    expect(client.testNetworkRoute).toHaveBeenCalledExactlyOnceWith({ kind: 'system' })
    expect(await screen.findByText('已检测到系统代理：HTTP 127.0.0.1:7890')).toBeInTheDocument()
    expect(screen.getByText('连接代理服务器')).toBeInTheDocument()
    expect(screen.getByText('2 ms')).toBeInTheDocument()
    expect(screen.getByText('连通测试目标（github.com:443）')).toBeInTheDocument()
    expect(screen.getByText('88 ms')).toBeInTheDocument()
    expect(screen.getByText(/此测试仅验证 HTTPS 443/)).toBeInTheDocument()

    client.testNetworkRoute.mockResolvedValueOnce({
      ok: true,
      targetHost: 'github.com',
      targetPort: 443,
      checkedSystemProxy: true,
      detectedSystemProxy: null,
      steps: [
        { step: 'targetConnect', status: 'passed', durationMs: 65, failure: null, httpStatus: null },
      ],
    })
    await userEvent.click(button)
    expect(await screen.findByText('未检测到系统静态代理，已按直连测试')).toBeInTheDocument()
    expect(screen.getByText('65 ms')).toBeInTheDocument()

    // Direct mode hides the connectivity test button
    await choose('默认连接方式', '保持直连')
    expect(screen.queryByRole('button', { name: '测试连接' })).not.toBeInTheDocument()
  })

  it('tests the default custom proxy, renders classified errors, and clears stale results on edits', async () => {
    const client = testClient()
    render(<NetworkPane client={client} />)

    await choose('默认连接方式', '自定义代理')
    const button = await screen.findByRole('button', { name: '测试代理' })
    expect(button).toBeDisabled()

    await userEvent.type(screen.getByLabelText('代理地址'), '127.0.0.1')
    await userEvent.type(screen.getByLabelText('端口'), '7890')
    expect(button).toBeEnabled()

    // HTTP 407 failure on step 2
    client.testNetworkRoute.mockResolvedValueOnce({
      ok: false,
      targetHost: 'github.com',
      targetPort: 443,
      checkedSystemProxy: false,
      detectedSystemProxy: null,
      steps: [
        { step: 'proxyConnect', status: 'passed', durationMs: 3, failure: null, httpStatus: null },
        { step: 'targetConnect', status: 'failed', durationMs: 14, failure: 'authFailed', httpStatus: 407 },
      ],
    })
    await userEvent.click(button)
    expect(client.testNetworkRoute).toHaveBeenLastCalledWith({
      kind: 'proxy',
      proxyKind: 'socks5',
      host: '127.0.0.1',
      port: 7890,
      username: '',
      password: { kind: 'none' },
    })
    expect(await screen.findByText('代理认证失败（HTTP 407）')).toBeInTheDocument()

    // Editing port clears the stale result immediately
    await userEvent.type(screen.getByLabelText('端口'), '1')
    expect(screen.queryByText('代理认证失败（HTTP 407）')).not.toBeInTheDocument()

    // Step 1 connection refused skips step 2
    await userEvent.clear(screen.getByLabelText('端口'))
    await userEvent.type(screen.getByLabelText('端口'), '7891')
    await userEvent.type(screen.getByLabelText('用户名'), 'alice')
    client.testNetworkRoute.mockResolvedValueOnce({
      ok: false,
      targetHost: 'github.com',
      targetPort: 443,
      checkedSystemProxy: false,
      detectedSystemProxy: null,
      steps: [
        { step: 'proxyConnect', status: 'failed', durationMs: 1, failure: 'connectionRefused', httpStatus: null },
        { step: 'targetConnect', status: 'skipped', durationMs: null, failure: null, httpStatus: null },
      ],
    })
    await userEvent.click(button)
    expect(client.testNetworkRoute).toHaveBeenLastCalledWith({
      kind: 'proxy',
      proxyKind: 'socks5',
      host: '127.0.0.1',
      port: 7891,
      username: 'alice',
      password: { kind: 'stored', scope: 'network' },
    })
    expect(await screen.findByText('连接被拒绝')).toBeInTheDocument()
    expect(screen.getByText('未执行')).toBeInTheDocument()
  })

  it('tests per-feature custom proxies for translation and AI with their own secret scopes', async () => {
    const client = testClient()
    render(<NetworkPane client={client} />)

    await choose('邮件翻译', '自定义代理')
    const trHost = document.getElementById('network.translation.proxyHost') as HTMLInputElement
    const trPort = document.getElementById('network.translation.proxyPort') as HTMLInputElement
    const trUser = document.getElementById('network.translation.proxyUser') as HTMLInputElement
    const trBtn = screen.getByRole('button', { name: '测试邮件翻译代理' })
    expect(trBtn).toBeDisabled()

    await userEvent.type(trHost, '127.0.0.1')
    await userEvent.type(trPort, '1081')
    await userEvent.type(trUser, 'tr-user')
    await userEvent.click(trBtn)
    expect(client.testNetworkRoute).toHaveBeenLastCalledWith({
      kind: 'proxy',
      proxyKind: 'socks5',
      host: '127.0.0.1',
      port: 1081,
      username: 'tr-user',
      password: { kind: 'stored', scope: 'translation' },
    })

    await choose('AI 服务', '自定义代理')
    const aiHost = document.getElementById('network.ai.proxyHost') as HTMLInputElement
    const aiPort = document.getElementById('network.ai.proxyPort') as HTMLInputElement
    const aiUser = document.getElementById('network.ai.proxyUser') as HTMLInputElement
    const aiBtn = screen.getByRole('button', { name: '测试AI 服务代理' })

    await userEvent.type(aiHost, '127.0.0.1')
    await userEvent.type(aiPort, '1082')
    await userEvent.type(aiUser, 'ai-user')
    await userEvent.click(aiBtn)
    expect(client.testNetworkRoute).toHaveBeenLastCalledWith({
      kind: 'proxy',
      proxyKind: 'socks5',
      host: '127.0.0.1',
      port: 1082,
      username: 'ai-user',
      password: { kind: 'stored', scope: 'ai' },
    })
  })
})
