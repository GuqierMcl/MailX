import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import { WebStartupScreen } from '@/features/startup/web-startup-screen'
import { setActiveCsrfToken, type InstanceSettings } from '@/features/web-auth/auth-api'
import { WebInstanceSecurityContext, WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import * as exportControls from '@/features/attachment-export/save-settings'
import * as exportSummary from '@/features/attachment-export/export-summary'
import * as exportPage from '@/features/attachment-export/export-settings'
import { SettingsDialog } from './settings-dialog'

vi.mock('@/lib/host/env', async importOriginal => ({
  ...await importOriginal<typeof import('@/lib/host/env')>(), webTransport: true,
}))

const instance: InstanceSettings = {
  access: { publicOrigin: '', additionalOrigins: [], trustedProxies: [] }, pendingAccess: null,
  oidcCallbackUrl: null, oidc: null, pendingOidc: null, revision: 1, updateCheckEnabled: true,
  version: '1.2.3', externalMasterKey: true, bodyOrigin: '', startup: { state: 'ready', revision: 1 },
  remoteMcp: { mode: 'disabled' }, allowPrivateOutbound: false, allowedPrivateHosts: [], allowCustomProxies: false,
}
const button = (name: string) => screen.getByRole('button', { name })
const summary = () => screen.findByRole('button', { name: '配置附件转存' })
const detail = () => screen.findByRole('button', { name: '返回服务端' })
const success = (data: unknown) => Response.json({ ok: true, data })

function setup({ startup = false, overlay = false, configured = false, supported = true, beforeSettings }: {
  startup?: boolean; overlay?: boolean; configured?: boolean; supported?: boolean; beforeSettings?: () => Promise<void>
} = {}) {
  const session: WebSession = {
    instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
    owner: { email: 'user@example.test', displayName: 'Test', totpEnabled: false },
    onLoggedOut: vi.fn(), notifyOtherTabs: vi.fn(), updateSession: vi.fn(),
  }
  const settings = { enabled: configured, revision: 1, independent: false, folder: configured ? { id: 'a', path: '合同' } : null }
  const close = vi.fn()
  const client = testClient()
  const calls = vi.fn<typeof window.fetch>(async url => {
    if (String(url).endsWith('/instance_get_settings')) return success(instance)
    if (String(url).endsWith('/attachment-exports/settings')) {
      await beforeSettings?.()
      return success(supported ? { mounted: true, problem: null, settings } : { supported })
    }
    if (String(url).includes('/directories?id=')) return success({ items: [{ id: 'a', path: '合同' }], trail: [], hasMore: false })
    if (String(url).endsWith('/jobs/summary')) return success({ active: 0, attention: 0, latest: null })
    if (String(url).endsWith('/directories/favorites')) return success([])
    throw new Error('Unexpected request ' + url)
  })
  vi.stubGlobal('fetch', calls)
  setActiveCsrfToken('test')
  const content = startup ? <WebStartupScreen client={client} overlay={overlay} showSettings setShowSettings={close} status={null} queryFailed={false} retrying={false} onAction={vi.fn()} />
    : <SettingsDialog client={client} target={{ section: 'server' }} onClose={close} />
  const ui = (sessionGeneration: number, csrfToken: string) => <WebSessionContext.Provider value={{ ...session, sessionGeneration }}>
    <WebInstanceSecurityContext.Provider value={{ csrfToken }}>{content}</WebInstanceSecurityContext.Provider>
  </WebSessionContext.Provider>
  const view = render(ui(1, 'test'))
  const rotate = () => {
    setActiveCsrfToken('session-2')
    view.rerender(ui(2, 'session-2'))
  }
  return { close, calls, client, rotate }
}

afterEach(() => { setActiveCsrfToken(null); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('server attachment export navigation', () => {
  it.each([false, true])('discards the pending removal and proof on a new session (startup=%s)', async startup => {
    const { calls, rotate } = setup({ startup, configured: true })
    const configure = await summary()
    const normal = calls.getMockImplementation()!
    const item = { id: 7, account: 'm', path: '合同', folder: 'a', name: 'one.txt', checked: false, kind: 'copy', size: 10, created: 1 }
    calls.mockImplementation(async (url, init) => {
      if (String(url).includes('/files?')) return success({ items: [item], hasMore: false, accounts: [] })
      if (String(url).endsWith('/files/verify')) return success({ ...item, checked: true, shared: false, problem: null })
      if (String(url).endsWith('/files/preview-delete')) return success({ last: [7], interrupted: [] })
      return normal(url, init)
    })
    fireEvent.change(screen.getByLabelText('主站地址'), { target: { value: 'https://draft.example.test' } })
    await userEvent.click(configure)
    await userEvent.click(await screen.findByRole('tab', { name: '文件' }))
    const file = await screen.findByRole('checkbox', { name: /one.txt/ })
    await waitFor(() => expect(file).toBeEnabled())
    await userEvent.click(file)
    await userEvent.click(button('删除选中位置 (1)'))
    const proof = await screen.findByLabelText(/密码/)
    await userEvent.type(proof, 'local-test')
    expect(button('删除选中位置')).toBeEnabled()
    rotate()
    await waitFor(() => expect(proof).not.toBeInTheDocument())
    expect(await screen.findByLabelText('主站地址')).toHaveValue('https://draft.example.test')
    await userEvent.click(await summary())
    await userEvent.click(await screen.findByRole('tab', { name: '文件' }))
    expect(await screen.findByRole('checkbox', { name: /one.txt/ })).not.toBeChecked()
    expect(calls.mock.calls.filter(([url]) => String(url).endsWith('/files/preview-delete'))).toHaveLength(1)
    expect(calls.mock.calls.some(([url]) => String(url).endsWith('/files/delete'))).toBe(false)
  })
  it.each([false, true])('keeps the server form mounted when export details crash (startup=%s)', async startup => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const failure = vi.spyOn(exportPage, 'ExportSettingsPage').mockImplementation(() => { throw new Error('detail failed') })
    const { client, close } = setup({ startup })
    const configure = await summary()
    const field = screen.getByLabelText('主站地址')
    fireEvent.change(field, { target: { value: 'https://draft.example.test' } })
    await userEvent.click(configure)
    expect(await screen.findByText('无法显示附件转存设置。')).toBeVisible()
    expect(screen.queryByText('无法显示此设置页')).toBeNull()
    expect(screen.queryByText(/再刷新页面/)).toBeNull()
    expect(client.reportUiFailure).toHaveBeenCalledExactlyOnceWith('app')
    failure.mockRestore()
    await userEvent.click(button('重试'))
    expect(await screen.findByRole('button', { name: '设置默认目录' })).toBeVisible()
    await userEvent.click(await detail())
    expect(screen.getByLabelText('主站地址')).toBe(field)
    expect(field).toHaveValue('https://draft.example.test')
    expect(close).not.toHaveBeenCalled()
  })

  it('contains failures of the export settings hook without losing the server draft', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const { client } = setup()
    const configure = await summary()
    const field = screen.getByLabelText('主站地址')
    fireEvent.change(field, { target: { value: 'https://draft.example.test' } })
    const failure = vi.spyOn(exportControls, 'useExportControls').mockImplementation(() => { throw new Error('hook failed') })
    await userEvent.click(configure)
    expect(await screen.findByText('无法显示附件转存设置。')).toBeVisible()
    expect(client.reportUiFailure).toHaveBeenCalledWith('app')
    failure.mockRestore()
    await userEvent.keyboard('{Escape}')
    expect(await summary()).toBeVisible()
    expect(screen.getByLabelText('主站地址')).toBe(field)
    expect(field).toHaveValue('https://draft.example.test')
  })

  it('keeps an untouched preview of current values and restores the server draft, scroll and focus', async () => {
    const { close, calls } = setup()
    const configure = await summary()
    expect(screen.queryByText('基本设置')).toBeNull()
    expect(screen.queryByText('转存管理')).toBeNull()
    expect(calls.mock.calls.map(([url]) => String(url)).filter(url => url.includes('attachment-exports')))
      .toEqual(['/api/v1/attachment-exports/settings'])
    const field = screen.getByLabelText('主站地址')
    fireEvent.change(field, { target: { value: 'https://draft.example.test' } })
    const scroll = screen.getByRole('main').lastElementChild!
    scroll.scrollTo = vi.fn()
    scroll.scrollTop = 182
    await userEvent.click(configure)
    await detail()
    expect(scroll.scrollTo).toHaveBeenLastCalledWith(0, 0)
    expect(field).not.toBeVisible()
    expect(await screen.findByRole('button', { name: '设置默认目录' })).toBeEnabled()
    await userEvent.keyboard('{Escape}')
    expect(await summary()).toHaveFocus()
    expect(scroll.scrollTo).toHaveBeenLastCalledWith(0, 182)
    expect(field).toBeVisible()
    expect(field).toHaveValue('https://draft.example.test')
    expect(close).not.toHaveBeenCalled()
    await userEvent.click(configure)
    await userEvent.click(button('服务端'))
    expect(await summary()).toHaveFocus()
    await userEvent.click(configure)
    await userEvent.click(button('关闭'))
    expect(close).toHaveBeenCalledOnce()
  })

  it('opens the picker on first enable, then closes only one layer at a time', async () => {
    const { calls, close } = setup()
    await summary()
    const toggle = screen.getByRole('switch', { name: '启用附件转存' })
    await userEvent.click(toggle)
    await screen.findByRole('button', { name: '设为默认 合同' })
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '设置默认目录' })).toBeNull())
    expect(button('设置默认目录')).toBeVisible()
    await userEvent.click(await detail())
    expect(toggle).toHaveFocus()
    expect(toggle).not.toBeChecked()
    expect(calls.mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(false)
    expect(close).not.toHaveBeenCalled()
  })

  it('keeps focus and reports a late storage method failure after going back', async () => {
    const { calls } = setup({ configured: true })
    await userEvent.click(await summary())
    const independent = await screen.findByRole('radio', { name: '始终创建独立副本' })
    let finish!: (response: Response) => void
    calls.mockReturnValueOnce(new Promise<Response>(resolve => { finish = resolve }))
    await userEvent.click(independent)
    await waitFor(() => expect(button('更改默认目录')).toBeDisabled())
    await userEvent.click(await detail())
    expect(await summary()).toHaveFocus()
    expect(screen.getByRole('switch', { name: '启用附件转存' })).toHaveAttribute('aria-disabled', 'true')
    finish(Response.json({ ok: false, error: { code: 'attachment_export', field: 'permission' } }, { status: 403 }))
    expect(await screen.findByText(/权限不足/)).toBeVisible()
    expect(screen.getByText('优先使用硬链接')).toBeVisible()
    expect(calls.mock.calls.filter(([, init]) => init?.method === 'PATCH')).toHaveLength(1)
  })

  it('clears the nested page and resets scroll when switching sections', async () => {
    const { calls } = setup()
    await userEvent.click(await summary())
    await detail()
    const scroll = screen.getByRole('main').lastElementChild!
    scroll.scrollTop = 182
    await userEvent.click(button('通用'))
    expect(screen.queryByRole('button', { name: '返回服务端' })).toBeNull()
    expect(scroll.scrollTop).toBe(0)
    await userEvent.click(button('服务端'))
    expect(await summary()).toBeVisible()
    expect(calls.mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(false)
  })

  it('keeps the overview usable when the export summary crashes', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const failure = vi.spyOn(exportSummary, 'ExportSettingsSummary').mockImplementation(() => { throw new Error('summary failed') })
    const { client } = setup()
    expect(await screen.findByText('无法显示附件转存设置。')).toBeVisible()
    expect(screen.queryByText('无法显示此设置页')).toBeNull()
    expect(screen.queryByText(/再刷新页面/)).toBeNull()
    expect(client.reportUiFailure).toHaveBeenCalledExactlyOnceWith('app')
    const field = screen.getByLabelText('主站地址')
    fireEvent.change(field, { target: { value: 'https://draft.example.test' } })
    failure.mockRestore()
    await userEvent.click(button('重试'))
    expect(await summary()).toBeVisible()
    expect(screen.getByLabelText('主站地址')).toBe(field)
    expect(field).toHaveValue('https://draft.example.test')
  })

  it.each([false, true])('hides export controls on an unsupported server without another request (startup=%s)', async startup => {
    const { calls } = setup({ startup, supported: false })
    await screen.findByLabelText('主站地址')
    await waitFor(() => expect(screen.queryByText('附件转存')).toBeNull())
    expect(screen.queryByRole('button', { name: '配置附件转存' })).toBeNull()
    if (!startup) {
      await userEvent.type(screen.getByRole('combobox', { name: '搜索设置' }), 'NAS')
      expect(document.querySelector('[data-settings-search-option^="server.exports"]')).toBeNull()
    }
    expect(calls.mock.calls.filter(([url]) => String(url).includes('attachment-exports'))).toHaveLength(1)
  })

  it.each([false, true])('waits for the first settings response before offering NAS search results (supported=%s)', async supported => {
    let finish!: () => void
    const pending = new Promise<void>(resolve => { finish = resolve })
    const { calls } = setup({ supported, beforeSettings: () => pending })
    await screen.findByLabelText('主站地址')
    expect(screen.queryByText('附件转存')).toBeNull()
    const input = screen.getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, 'NAS')
    const result = () => document.querySelector('[data-settings-search-option="server.exports"]')
    expect(result()).toBeNull()
    await userEvent.keyboard('{Enter}')
    expect(screen.queryByRole('button', { name: '返回服务端' })).toBeNull()
    await act(async () => { finish() })
    if (supported) await waitFor(() => expect(result()).toBeVisible())
    else {
      await waitFor(() => expect(screen.queryByText('附件转存')).toBeNull())
      expect(result()).toBeNull()
    }
    expect(input).toHaveValue('NAS')
    expect(calls.mock.calls.filter(([url]) => String(url).includes('attachment-exports'))).toHaveLength(1)
  })

  it('keeps the overview retry available after a failed first read and restores search on success', async () => {
    const beforeSettings = vi.fn<() => Promise<void>>().mockRejectedValueOnce(new Error('offline')).mockResolvedValue(undefined)
    setup({ beforeSettings })
    const retry = await screen.findByRole('button', { name: '重新检测' })
    const input = screen.getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, '转存任务')
    expect(document.querySelector('[data-settings-search-option^="server.exports"]')).toBeNull()
    await userEvent.click(retry)
    await summary()
    await waitFor(() => expect(document.querySelector('[data-settings-search-option="server.exports.jobs"]')).toBeVisible())
    expect(beforeSettings).toHaveBeenCalledTimes(2)
  })

  it('hides the export search entries without a web session', async () => {
    render(<SettingsDialog client={testClient()} target={{ section: 'general' }} onClose={vi.fn()} />)
    await userEvent.type(screen.getByRole('combobox', { name: '搜索设置' }), 'NAS')
    expect(document.querySelector('[data-settings-search-option^="server.exports"]')).toBeNull()
    expect(screen.queryByRole('button', { name: '服务端' })).toBeNull()
  })

  it.each(['NAS', '独立副本', '迁移', 'attachment exports', '附件 转存'])('opens the matching detail group from search for %s', async term => {
    setup()
    await summary()
    const input = screen.getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, term + '{Enter}')
    await detail()
    const expected = term === '独立副本' ? 'server.exports.method' : term === '迁移' ? 'server.exports.folder' : 'server.exports'
    await waitFor(() => expect(document.querySelector('.settings-anchor-flash')).toHaveAttribute('data-settings-anchor', expected))
    await userEvent.click(button('返回服务端'))
    expect(await summary()).toHaveFocus()
  })

  it('scrolls to the server setting only once when search leaves export details', async () => {
    setup()
    await userEvent.click(await summary())
    await screen.findByRole('button', { name: '设置默认目录' })
    const scroll = vi.spyOn(Element.prototype, 'scrollIntoView')
    await userEvent.type(screen.getByRole('combobox', { name: '搜索设置' }), '主密钥{Enter}')
    const target = document.querySelector('[data-settings-anchor="server.runtime"]')
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
    expect(scroll.mock.contexts.filter(element => element === target)).toHaveLength(1)
  })

  it('clears search when opening attachment export details from server overview', async () => {
    setup()
    const configure = await summary()
    const input = screen.getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, '主密钥{Enter}')
    expect(input).toHaveValue('主密钥')
    expect(screen.getByTestId('settings-search-panel')).toBeVisible()
    await userEvent.click(configure)
    await detail()
    expect(input).toHaveValue('')
    expect(screen.queryByTestId('settings-search-panel')).toBeNull()
    expect(screen.getByRole('navigation', { name: '设置' })).not.toHaveAttribute('inert')
  })

  it.each([false, true])('allows startup navigation and nested picker interaction (overlay=%s)', async overlay => {
    const { close } = setup({ startup: true, overlay })
    await userEvent.click(await summary())
    await userEvent.click(await screen.findByRole('button', { name: '设置默认目录' }))
    const candidate = await screen.findByRole('button', { name: '设为默认 合同' })
    await userEvent.click(candidate)
    const confirm = await screen.findByRole('dialog', { name: '设置默认目录' })
    await waitFor(() => expect(confirm).toContainElement(document.activeElement as HTMLElement))
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '设置默认目录' })).toBeNull())
    expect(button('取消')).toBeVisible()
    await userEvent.keyboard('{Escape}')
    expect(button('设置默认目录')).toBeVisible()
    await userEvent.click(await detail())
    expect(await summary()).toBeVisible()
    expect(close).not.toHaveBeenCalled()
  })
})
