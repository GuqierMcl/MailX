import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { McpStatus } from '@/features/mcp/types'
import { Toaster } from '@/components/ui/toast'
import { SettingsDialog, type SettingsTarget } from './settings-dialog'

const SNIPPET = JSON.stringify({ mcpServers: { mailx: { command: '/opt/MailX/mailx-mcp', args: ['--discovery', '/data/mcp-discovery.json'] } } }, null, 2)

// jsdom has no Tauri webview; the pane under test is the desktop one.
vi.mock('@/lib/host', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/host')>()), supports: () => true }))

function renderMcp(client = testClient(), target: SettingsTarget = { section: 'mcp' }) {
  render(<><SettingsDialog client={client} target={target} onClose={vi.fn()} /><Toaster /></>)
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

/** A client whose status the test pushes by hand. */
function pushableClient(initial: McpStatus = { state: 'off' }) {
  const client = testClient()
  let listener: (status: McpStatus) => void = () => undefined
  client.getMcpStatus.mockResolvedValue(initial)
  client.onMcpStatus.mockImplementation((next) => { listener = next; return () => undefined })
  return { client, push: (status: McpStatus) => listener(status) }
}

afterEach(() => vi.restoreAllMocks())

describe('settings dialog navigation', () => {
  it('groups pages under headings, with 关于 at the foot of the navigation', () => {
    const { dialog } = renderMcp(testClient(), { section: 'general' })
    const nav = within(dialog).getByRole('navigation', { name: '设置' })
    const groups = within(nav).getAllByTestId(/^settings-nav-group-/)
    expect(groups.map((group) => group.getAttribute('data-testid'))).toEqual(['settings-nav-group-app', 'settings-nav-group-mail', 'settings-nav-group-integrations'])
    const names = (group: HTMLElement) => within(group).getAllByRole('button').map((button) => button.textContent)
    expect(groups.map(names)).toEqual([['通用', '网络', '外观', '此刻', '快捷键', '通知'], ['收信', '发信', '增强', '翻译', '规则', '分类', '标签', '本机存储', '离线存储', '隐私与安全', '邮件加密'], ['AI', 'MCP', '同步与备份']])
    expect(groups.map((group) => group.firstElementChild?.textContent)).toEqual(['应用', '邮件', '集成'])
  })

  it('opens the MCP page for the mcp target and switches to it from the nav', async () => {
    const { dialog } = renderMcp(testClient(), { section: 'mcp' })
    expect(await within(dialog).findByRole('switch', { name: '开启 MCP 服务器' })).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '通用' }))
    expect(within(dialog).queryByRole('switch', { name: '开启 MCP 服务器' })).not.toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: 'MCP' }))
    expect(await within(dialog).findByRole('switch', { name: '开启 MCP 服务器' })).toBeInTheDocument()
  })
})

describe('MCP settings page', () => {
  it('lists all requested agents and keeps manual setup explicit', async () => {
    const { client } = renderMcp()
    for (const name of ['Claude Code', 'Codex', 'Cursor', 'OpenCode', 'Hermes', 'Trae', 'Kimi Code', 'ZCode', 'Antigravity', 'DeepSeek Harness']) {
      expect(await screen.findByText(name)).toBeInTheDocument()
    }
    expect(screen.queryByRole('button', { name: '接入 DeepSeek Harness' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '复制 DeepSeek Harness 配置' })).toBeInTheDocument()
    expect(client.setMcpEnabled).not.toHaveBeenCalled()
  })

  it('adds a client configuration without claiming a live connection or enabling MCP', async () => {
    const { client } = renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '接入 Claude Code' }))
    expect(client.setupMcpAgent).toHaveBeenCalledWith('claudeCode', false)
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
    expect(screen.getByRole('status', { name: '状态' })).toHaveTextContent('已关闭')
    expect(screen.queryByRole('list', { name: '已连接的客户端' })).not.toBeInTheDocument()
    expect(client.setMcpEnabled).not.toHaveBeenCalled()
  })

  it('prevents duplicate setup while a host operation is pending', async () => {
    const client = testClient()
    let finish: () => void = () => undefined
    const agent = (await client.getMcpAgents())[0]
    client.setupMcpAgent.mockImplementation(() => new Promise((resolve) => { finish = () => resolve({ state: 'configured', agent: { ...agent, configuration: 'configured' } }) }))
    renderMcp(client)
    const connect = await screen.findByRole('button', { name: '接入 Claude Code' })
    await userEvent.dblClick(connect)
    expect(client.setupMcpAgent).toHaveBeenCalledOnce()
    expect(screen.getByRole('button', { name: '接入 Codex' })).toBeDisabled()
    finish()
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
  })

  it.each(['Cursor', 'Trae'])('leaves a %s import awaiting its client confirmation', async (name) => {
    renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: `接入 ${name}` }))
    expect(await screen.findByText('已打开客户端导入，请在客户端中完成确认。')).toBeInTheDocument()
    expect(screen.queryByText('已添加配置')).not.toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '已连接的客户端' })).not.toBeInTheDocument()
  })

  it('requires an explicit choice before replacing a conflicting client entry', async () => {
    const client = testClient()
    const agents = await client.getMcpAgents()
    client.getMcpAgents.mockResolvedValue(agents.map((agent) => agent.id === 'codex' ? { ...agent, configuration: 'conflict' } : agent))
    renderMcp(client)
    await userEvent.click(await screen.findByRole('button', { name: '接入 Codex' }))
    const first = await screen.findByRole('alertdialog')
    expect(first).toHaveTextContent('其他 MailX 安装位置或数据目录')
    expect(client.setupMcpAgent).not.toHaveBeenCalled()
    await userEvent.click(within(first).getByRole('button', { name: '取消' }))
    expect(client.setupMcpAgent).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '接入 Codex' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '替换 MailX 条目' }))
    await waitFor(() => expect(client.setupMcpAgent).toHaveBeenCalledWith('codex', true))
  })

  it('removes only the selected client configuration', async () => {
    const { client } = renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '接入 Claude Code' }))
    await userEvent.click(await screen.findByRole('button', { name: '移除 Claude Code 配置' }))
    expect(client.removeMcpAgent).toHaveBeenCalledWith('claudeCode')
    expect(await screen.findByText('已移除 MailX 配置，请重载客户端以断开连接。')).toBeInTheDocument()
    expect(client.setMcpEnabled).not.toHaveBeenCalled()
  })

  it('checks the bridge without presenting the check as a live agent connection', async () => {
    const { client } = renderMcp()
    await userEvent.click(screen.getByRole('button', { name: '检查 MailX 连接' }))
    expect(await screen.findByText('MailX 连接正常；智能体尚未连接时，请重载客户端。')).toBeInTheDocument()
    expect(client.diagnoseMcp).toHaveBeenCalledOnce()
    expect(client.getEmail).not.toHaveBeenCalled()
    expect(client.listEmails).not.toHaveBeenCalled()
    expect(screen.queryByRole('list', { name: '已连接的客户端' })).not.toBeInTheDocument()
  })

  it('gives the next step when the server is disabled and when setup fails', async () => {
    const client = testClient()
    client.diagnoseMcp.mockResolvedValue({ ok: false, code: 'disabled' })
    client.setupMcpAgent.mockRejectedValue(new Error('failed'))
    renderMcp(client)
    await userEvent.click(screen.getByRole('button', { name: '检查 MailX 连接' }))
    expect(await screen.findByText('请先在上方开启 MCP 服务器，再重新检查。')).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('button', { name: '接入 OpenCode' }))
    expect(await screen.findByText('无法完成 MCP 接入')).toBeInTheDocument()
    expect(screen.queryByText('已添加配置')).not.toBeInTheDocument()
  })

  it('keeps an import failure on its client row and clears it while retrying', async () => {
    const client = testClient()
    const agent = (await client.getMcpAgents()).find((agent) => agent.id === 'cursor')!
    client.setupMcpAgent.mockResolvedValueOnce({ state: 'unavailable', agent })
    renderMcp(client)
    const connect = await screen.findByRole('button', { name: '接入 Cursor' })
    const row = connect.closest('[data-slot="field"]') as HTMLElement
    await userEvent.click(connect)
    expect(await within(row).findByRole('alert')).toHaveTextContent('无法自动接入，请复制配置后手动添加。')
    const otherRow = screen.getByRole('button', { name: '接入 Codex' }).closest('[data-slot="field"]') as HTMLElement
    expect(within(otherRow).queryByRole('alert')).not.toBeInTheDocument()

    let finish: () => void = () => undefined
    client.setupMcpAgent.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ state: 'handoff', agent }) }))
    await userEvent.click(connect)
    expect(within(row).queryByRole('alert')).not.toBeInTheDocument()
    finish()
    expect(await within(row).findByText('已打开客户端导入，请在客户端中完成确认。')).toBeInTheDocument()
    expect(within(row).queryByText('未配置')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '检查配置' }))
    await waitFor(() => expect(within(row).queryByText('已打开客户端导入，请在客户端中完成确认。')).not.toBeInTheDocument())
  })

  it('keeps thrown diagnostics errors in the connection check group', async () => {
    const client = testClient()
    client.diagnoseMcp.mockRejectedValueOnce(new Error('diagnostic failed'))
    renderMcp(client)
    const check = screen.getByRole('button', { name: '检查 MailX 连接' })
    const group = check.closest('section') as HTMLElement
    await userEvent.click(check)
    expect(await within(group).findByRole('alert')).toBeInTheDocument()
    const agentGroup = (await screen.findByRole('button', { name: '接入 Cursor' })).closest('section') as HTMLElement
    expect(within(agentGroup).queryByRole('alert')).not.toBeInTheDocument()
  })

  it('copies the selected client format instead of the generic JSON', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '复制 Codex 配置' }))
    expect(writeText).toHaveBeenLastCalledWith(expect.stringContaining('[mcp_servers.mailx]'))
    await userEvent.click(screen.getByRole('button', { name: '复制 OpenCode 配置' }))
    expect(JSON.parse(writeText.mock.calls.at(-1)![0] as string)).toMatchObject({ mcp: { servers: { mailx: { type: 'local', command: ['/opt/MailX/mailx-mcp', '--discovery', '/data/mcp-discovery.json'] } } } })
    await userEvent.click(screen.getByRole('button', { name: '复制 Hermes 配置' }))
    expect(writeText).toHaveBeenLastCalledWith('mcp_servers:\n  mailx:\n    command: "/opt/MailX/mailx-mcp"\n    args:\n      - "--discovery"\n      - "/data/mcp-discovery.json"\n')
    await userEvent.click(screen.getByRole('button', { name: '复制 Kimi Code 配置' }))
    expect(JSON.parse(writeText.mock.calls.at(-1)![0] as string)).toEqual(JSON.parse(SNIPPET))
    await userEvent.click(screen.getByRole('button', { name: '复制 ZCode 配置' }))
    expect(JSON.parse(writeText.mock.calls.at(-1)![0] as string)).toEqual({ mcp: { servers: { mailx: { command: '/opt/MailX/mailx-mcp', args: ['--discovery', '/data/mcp-discovery.json'] } } } })
    await userEvent.click(screen.getByRole('button', { name: '复制 Antigravity 配置' }))
    expect(JSON.parse(writeText.mock.calls.at(-1)![0] as string)).toEqual(JSON.parse(SNIPPET))
  })

  it('sets up and removes ZCode without claiming a live connection', async () => {
    const { client } = renderMcp()
    expect(await screen.findByText('使用 ZCode 用户级配置，已打开的任务中发送 /reload 后生效。')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '接入 ZCode' }))
    expect(client.setupMcpAgent).toHaveBeenCalledWith('zcode', false)
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
    expect(screen.getByRole('status', { name: '状态' })).toHaveTextContent('已关闭')
    await userEvent.click(screen.getByRole('button', { name: '移除 ZCode 配置' }))
    expect(client.removeMcpAgent).toHaveBeenCalledWith('zcode')
    expect(await screen.findByText('已移除 MailX 配置，请重载客户端以断开连接。')).toBeInTheDocument()

    const agents = await client.getMcpAgents()
    client.getMcpAgents.mockResolvedValueOnce(agents.map((agent) => agent.id === 'zcode' ? { ...agent, configuration: 'unavailable', available: false } : agent))
    await userEvent.click(screen.getByRole('button', { name: '检查配置' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '接入 ZCode' })).toBeDisabled())
    expect(screen.getByRole('button', { name: '复制 ZCode 配置' })).toBeEnabled()
    expect(screen.getByText('当前无法自动接入，可复制配置后手动添加。')).toBeInTheDocument()
    expect(screen.queryByText('使用 ZCode 用户级配置，已打开的任务中发送 /reload 后生效。')).not.toBeInTheDocument()
  })

  it('sets up and removes Hermes and disables automatic setup when unavailable', async () => {
    const { client } = renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '接入 Hermes' }))
    expect(client.setupMcpAgent).toHaveBeenCalledWith('hermes', false)
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('button', { name: '移除 Hermes 配置' }))
    expect(client.removeMcpAgent).toHaveBeenCalledWith('hermes')
    expect(await screen.findByText('已移除 MailX 配置，请重载客户端以断开连接。')).toBeInTheDocument()

    const agents = await client.getMcpAgents()
    client.getMcpAgents.mockResolvedValueOnce(agents.map((agent) => agent.id === 'hermes' ? { ...agent, configuration: 'unavailable', available: false } : agent))
    await userEvent.click(screen.getByRole('button', { name: '检查配置' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '接入 Hermes' })).toBeDisabled())
    expect(screen.getByRole('button', { name: '复制 Hermes 配置' })).toBeEnabled()
  })

  it('sets up and removes Kimi Code and disables automatic setup when unavailable', async () => {
    const { client } = renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '接入 Kimi Code' }))
    expect(client.setupMcpAgent).toHaveBeenCalledWith('kimiCode', false)
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('button', { name: '移除 Kimi Code 配置' }))
    expect(client.removeMcpAgent).toHaveBeenCalledWith('kimiCode')
    expect(await screen.findByText('已移除 MailX 配置，请重载客户端以断开连接。')).toBeInTheDocument()

    const agents = await client.getMcpAgents()
    client.getMcpAgents.mockResolvedValueOnce(agents.map((agent) => agent.id === 'kimiCode' ? { ...agent, configuration: 'unavailable', available: false } : agent))
    await userEvent.click(screen.getByRole('button', { name: '检查配置' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '接入 Kimi Code' })).toBeDisabled())
    expect(screen.getByRole('button', { name: '复制 Kimi Code 配置' })).toBeEnabled()
  })

  it('sets up and removes Antigravity and disables automatic setup when unavailable', async () => {
    const { client } = renderMcp()
    await userEvent.click(await screen.findByRole('button', { name: '接入 Antigravity' }))
    expect(client.setupMcpAgent).toHaveBeenCalledWith('antigravity', false)
    expect(await screen.findByText('已添加配置，请重载客户端以连接。')).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('button', { name: '移除 Antigravity 配置' }))
    expect(client.removeMcpAgent).toHaveBeenCalledWith('antigravity')
    expect(await screen.findByText('已移除 MailX 配置，请重载客户端以断开连接。')).toBeInTheDocument()

    const agents = await client.getMcpAgents()
    client.getMcpAgents.mockResolvedValueOnce(agents.map((agent) => agent.id === 'antigravity' ? { ...agent, configuration: 'unavailable', available: false } : agent))
    await userEvent.click(screen.getByRole('button', { name: '检查配置' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '接入 Antigravity' })).toBeDisabled())
    expect(screen.getByRole('button', { name: '复制 Antigravity 配置' })).toBeEnabled()
  })

  it('asks for confirmation before turning the server on, and cancel keeps it off', async () => {
    const { client } = renderMcp()
    const toggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    await userEvent.click(toggle)
    const confirm = await screen.findByRole('alertdialog')
    expect(confirm).toHaveTextContent('读取所有账号的邮件和草稿')
    expect(confirm).toHaveTextContent('创建、修改和删除草稿')
    expect(confirm).toHaveTextContent('直接发送邮件，无需逐封确认')
    expect(confirm).toHaveTextContent('已读和星标会尝试同步到服务器')
    expect(confirm).toHaveTextContent('移动会写回服务器')
    expect(confirm).toHaveTextContent('归档遵循各账号的归档设置')
    expect(confirm).toHaveTextContent('默认不能删除收到的邮件')
    expect(confirm).toHaveTextContent('同一系统用户下的程序都可连接')
    expect(confirm).toHaveTextContent('读取本机文件作为附件')
    expect(confirm).toHaveTextContent('随时在这里关闭')
    expect(client.setMcpEnabled).not.toHaveBeenCalled()
    await userEvent.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(client.setMcpEnabled).not.toHaveBeenCalled()
    expect(toggle).not.toBeChecked()
  })

  it('turns the server on after confirming and off again without asking', async () => {
    const { client } = renderMcp()
    const toggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    await userEvent.click(toggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    await waitFor(() => expect(client.setMcpEnabled).toHaveBeenCalledWith(true))
    await waitFor(() => expect(toggle).toBeChecked())
    await userEvent.click(toggle)
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.setMcpEnabled).toHaveBeenLastCalledWith(false))
    await waitFor(() => expect(toggle).not.toBeChecked())
  })

  it('shows a failed change and leaves the switch where it was', async () => {
    const client = testClient()
    client.setMcpEnabled.mockRejectedValue(new Error('boom'))
    renderMcp(client)
    const toggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    await userEvent.click(toggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    expect(await screen.findByText('无法更改 MCP 服务器设置')).toBeInTheDocument()
    expect(toggle).not.toBeChecked()
  })

  it('keeps Trash permission off by default, confirms before enabling, shows persistent notice, and turns off cleanly', async () => {
    const { client } = renderMcp()
    const mcpToggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    const trashToggle = screen.getByRole('switch', { name: '允许外部 Agent 将邮件移入废纸篓' })
    expect(trashToggle).not.toBeChecked()
    expect(trashToggle).toHaveAttribute('aria-disabled', 'true')

    await userEvent.click(mcpToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    await waitFor(() => expect(trashToggle).not.toHaveAttribute('aria-disabled', 'true'))
    expect(screen.queryByRole('note')).not.toBeInTheDocument()

    await userEvent.click(trashToggle)
    const confirm = await screen.findByRole('alertdialog')
    expect(confirm).toHaveTextContent('移入对应废纸篓')
    expect(confirm).toHaveTextContent('不会开放清空废纸篓、永久删除')
    expect(client.setMcpAllowTrash).not.toHaveBeenCalled()
    await userEvent.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(client.setMcpAllowTrash).not.toHaveBeenCalled()
    expect(trashToggle).not.toBeChecked()

    await userEvent.click(trashToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '允许移入废纸篓' }))
    await waitFor(() => expect(client.setMcpAllowTrash).toHaveBeenCalledWith(true))
    await waitFor(() => expect(trashToggle).toBeChecked())
    expect(await screen.findByRole('note')).toHaveTextContent('当前已允许已连接的外部程序将邮件移入废纸篓')

    await userEvent.click(trashToggle)
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.setMcpAllowTrash).toHaveBeenLastCalledWith(false))
    await waitFor(() => expect(trashToggle).not.toBeChecked())
    expect(screen.queryByRole('note')).not.toBeInTheDocument()

    // Turning the MCP server off clears allowTrash so re-enabling requires confirming again.
    await userEvent.click(trashToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '允许移入废纸篓' }))
    await waitFor(() => expect(trashToggle).toBeChecked())
    await userEvent.click(mcpToggle)
    await waitFor(() => expect(client.setMcpEnabled).toHaveBeenLastCalledWith(false))
    await waitFor(() => expect(trashToggle).not.toBeChecked())
    expect(trashToggle).toHaveAttribute('aria-disabled', 'true')
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
    await userEvent.click(mcpToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    await waitFor(() => expect(mcpToggle).toBeChecked())
    expect(trashToggle).not.toBeChecked()
  })

  it('allows turning off a lingering Trash permission even when the MCP server is off', async () => {
    const client = testClient()
    const base = await client.getSettings()
    let allowTrash = true
    let revision = base.revision
    client.getSettings.mockImplementation(async () => ({
      ...base,
      revision,
      settings: { ...base.settings, mcp: { enabled: false, allowTrash, readHtml: false, maxConnections: 32, excludedAccounts: [] } },
    }))
    client.setMcpAllowTrash.mockImplementation(async (next) => {
      allowTrash = next
      revision += 1
      return { state: 'off' }
    })
    renderMcp(client)
    const mcpToggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    const trashToggle = screen.getByRole('switch', { name: '允许外部 Agent 将邮件移入废纸篓' })
    expect(mcpToggle).not.toBeChecked()
    expect(trashToggle).toBeChecked()
    expect(trashToggle).not.toHaveAttribute('aria-disabled', 'true')
    expect(screen.getByRole('note')).toBeInTheDocument()

    await userEvent.click(trashToggle)
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.setMcpAllowTrash).toHaveBeenCalledWith(false))
    await waitFor(() => expect(trashToggle).not.toBeChecked())
    expect(trashToggle).toHaveAttribute('aria-disabled', 'true')
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
  })

  it('shows a failed Trash permission change and keeps the switch off', async () => {
    const client = testClient()
    client.setMcpAllowTrash.mockRejectedValue(new Error('denied'))
    renderMcp(client)
    await userEvent.click(await screen.findByRole('switch', { name: '开启 MCP 服务器' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    const trashToggle = screen.getByRole('switch', { name: '允许外部 Agent 将邮件移入废纸篓' })
    await waitFor(() => expect(trashToggle).not.toHaveAttribute('aria-disabled', 'true'))

    await userEvent.click(trashToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '允许移入废纸篓' }))
    expect(await screen.findByText('无法更改 MCP 废纸篓权限')).toBeInTheDocument()
    expect(trashToggle).not.toBeChecked()
  })

  it('renders off, running with the client name, and every failure reason', async () => {
    const { client, push } = pushableClient()
    renderMcp(client)
    expect(await screen.findByRole('status')).toHaveTextContent('已关闭')
    push({ state: 'running', clients: [] })
    expect(await screen.findByText('运行中，0 个客户端已连接')).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '已连接的客户端' })).not.toBeInTheDocument()
    push({ state: 'running', clients: [{ label: 'Claude Code' }, { label: null }, { label: 'Claude Code' }, { label: 'Cursor' }] })
    expect(await screen.findByText('运行中，4 个客户端已连接')).toBeInTheDocument()
    const list = screen.getByRole('list', { name: '已连接的客户端' })
    expect(within(list).getAllByRole('listitem').map((item) => item.textContent)).toEqual(['Claude Code ×2', '未知客户端', 'Cursor'])
    expect(screen.queryByText(/最近连接/)).not.toBeInTheDocument()
    const reasons = { endpointInUse: '已被占用', endpointCreateFailed: '无法创建本地通信端点', permissionDenied: '系统拒绝访问', discoveryWriteFailed: '无法写入连接信息文件', tokenUnavailable: '无法生成安全令牌', acceptFailed: '监听在运行中中断' }
    for (const [code, text] of Object.entries(reasons)) {
      push({ state: 'failed', code } as McpStatus)
      expect(await screen.findByText(new RegExp(`启动失败：.*${text}`))).toBeInTheDocument()
    }
  })

  it('copies the exact mcpServers snippet with --discovery and shows the command path', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    renderMcp()
    await userEvent.click(screen.getByRole('button', { name: '复制客户端配置' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(SNIPPET))
    expect(JSON.parse(writeText.mock.calls[0][0] as string)).toEqual({ mcpServers: { mailx: { command: '/opt/MailX/mailx-mcp', args: ['--discovery', '/data/mcp-discovery.json'] } } })
    expect(await screen.findByText('已复制客户端配置')).toBeInTheDocument()
  })

  it('keeps manual setup collapsed, shows shortened paths and copies full ones', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    renderMcp()
    const trigger = await screen.findByRole('button', { name: '手动配置' })
    expect(trigger).toHaveAttribute('aria-expanded', 'false')
    expect(screen.queryByTestId('mcp-command-path')).not.toBeInTheDocument()
    await userEvent.click(trigger)
    expect(await screen.findByTestId('mcp-command-path')).toHaveTextContent('/opt/MailX/mailx-mcp')
    expect(screen.getByTestId('mcp-discovery-path')).toHaveTextContent('~/data/mcp-discovery.json')
    await userEvent.click(screen.getByRole('button', { name: '复制连接信息文件路径' }))
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith('/data/mcp-discovery.json'))
    await userEvent.click(screen.getByRole('button', { name: '复制程序路径' }))
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith('/opt/MailX/mailx-mcp'))
  })

  it('requires confirmation to enable MCP readHtml and turns it off without prompting', async () => {
    const client = testClient()
    renderMcp(client)
    const mcpToggle = await screen.findByRole('switch', { name: '开启 MCP 服务器' })
    const readHtmlToggle = screen.getByRole('switch', { name: '允许外部 Agent 读取邮件 HTML 正文' })
    expect(readHtmlToggle).toHaveAttribute('aria-disabled', 'true')

    await userEvent.click(mcpToggle)
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '开启' }))
    await waitFor(() => expect(readHtmlToggle).not.toHaveAttribute('aria-disabled', 'true'))

    await userEvent.click(readHtmlToggle)
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('允许外部程序读取邮件 HTML 正文？')
    await userEvent.click(within(dialog).getByRole('button', { name: '允许读取 HTML' }))
    await waitFor(() => expect(client.setMcpReadHtml).toHaveBeenCalledWith(true))
    await waitFor(() => expect(readHtmlToggle).toBeChecked())
    expect(screen.getByRole('note')).toHaveTextContent('HTML 正文')

    await userEvent.click(readHtmlToggle)
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(client.setMcpReadHtml).toHaveBeenCalledWith(false))
    await waitFor(() => expect(readHtmlToggle).not.toBeChecked())
  })

  it('toggles excluded accounts and displays collapsible privacy-safe recent MCP activity', async () => {
    const first = exampleAccount()
    const client = testClient([first])
    client.getMcpActivity.mockResolvedValue([
      {
        timestamp: '2027-01-02T03:00:00.000Z',
        clientLabel: 'Claude Code',
        toolId: 'mailx_mail_search',
        resourceCount: 2,
        ok: true,
      },
      {
        timestamp: '2027-01-02T02:59:00.000Z',
        clientLabel: null,
        toolId: 'mailx_mail_undo',
        resourceCount: 0,
        ok: false,
        errorCode: 'conflict',
      },
    ])
    renderMcp(client)

    const accountCheckbox = await screen.findByRole('checkbox', { name: first.displayName })
    expect(accountCheckbox).toBeChecked()
    await userEvent.click(accountCheckbox)
    await waitFor(() => expect(client.setMcpExcludedAccounts).toHaveBeenCalledWith([first.id]))
    await waitFor(() => expect(accountCheckbox).not.toBeChecked())

    await userEvent.click(accountCheckbox)
    await waitFor(() => expect(client.setMcpExcludedAccounts).toHaveBeenCalledWith([]))
    await waitFor(() => expect(accountCheckbox).toBeChecked())

    const activityTrigger = screen.getByRole('button', { name: '最近调用记录' })
    expect(activityTrigger).toHaveAttribute('aria-expanded', 'false')
    await userEvent.click(activityTrigger)
    const activityList = await screen.findByRole('list', { name: '最近调用记录' })
    const items = within(activityList).getAllByRole('listitem')
    expect(items).toHaveLength(2)
    expect(items[0]).toHaveTextContent('Claude Code · mailx_mail_search')
    expect(items[0]).toHaveTextContent('成功')
    expect(items[1]).toHaveTextContent('未知客户端 · mailx_mail_undo')
    expect(items[1]).toHaveTextContent('conflict')
  })
})
