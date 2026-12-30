import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { testClient } from '@/features/accounts/test-fixtures'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from '@/features/mail/workbench'
import { NOW_AI_PROMPT_DISMISSED_KEY } from '@/features/now/now-page'
import { StartupGate } from '@/features/startup/startup-gate'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { ONBOARDING_COMPLETED_KEY } from './onboarding-storage'

afterEach(() => {
  localStorage.clear()
  vi.restoreAllMocks()
})

function renderWorkbench(client = createMockClient({ seed: 'empty' })) {
  render(
    <UpdaterProvider client={client}>
      {withTitleBar(<Workbench client={client} />)}
    </UpdaterProvider>,
  )
  return { client }
}

async function addManualAccountInline(email = 'first@example.com', name = '主邮箱') {
  await userEvent.click(await screen.findByRole('radio', { name: /IMAP\/SMTP/ }))
  await userEvent.click(screen.getByRole('button', { name: '下一步' }))
  for (const [label, value] of Object.entries({
    '邮箱地址': email,
    'IMAP 主机': 'imap.example.com',
    'SMTP 主机': 'smtp.example.com',
    'IMAP 登录用户名': email,
    'SMTP 登录用户名': email,
    '收发密码': 'synthetic-secret',
  })) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } })
  }
  await userEvent.click(screen.getByRole('button', { name: '下一步' }))
  const nameInput = await screen.findByLabelText('账号名称')
  await userEvent.clear(nameInput)
  await userEvent.type(nameInput, name)
  // Live left-pane preview updates as the user types the display name.
  expect(screen.getAllByText(name).length).toBeGreaterThan(0)
  await userEvent.click(screen.getByRole('button', { name: '完成' }))
}

describe('Welcome Island onboarding', () => {
  it('keeps the loading logo on screen without flashing the main workbench while initial accounts load', async () => {
    let resolveAccounts!: (accounts: []) => void
    const client = testClient()
    client.listAccounts.mockReturnValueOnce(new Promise((resolve) => { resolveAccounts = resolve }))
    render(
      <UpdaterProvider client={client}>
        {withTitleBar(<StartupGate client={client}><Workbench client={client} /></StartupGate>)}
      </UpdaterProvider>,
    )

    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalled())
    await waitFor(() => expect(client.listAccounts).toHaveBeenCalledTimes(1))
    expect(screen.getByRole('status', { name: '正在初始化本地数据' })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: '邮箱导航' })).not.toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()

    await act(async () => { resolveAccounts([]) })
    expect(await screen.findByRole('heading', { level: 1, name: '欢迎使用 MailX' })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: '邮箱导航' })).not.toBeInTheDocument()
  })

  it('supports empty seed with Now as the default startup view', async () => {
    const client = createMockClient({ seed: 'empty' })
    expect(await client.listAccounts()).toEqual([])
    expect((await client.getSettings()).settings.general.startupView).toBe('now')
  })

  it('walks through welcome -> inline account setup -> AI setup with consent & optional translation -> Now page', async () => {
    const client = createMockClient({ seed: 'empty' })
    const grantConsent = vi.spyOn(client, 'assistantGrantConsent')
    renderWorkbench(client)

    // Act 1: Welcome prologue
    expect(await screen.findByRole('heading', { level: 1, name: '欢迎使用 MailX' })).toBeInTheDocument()
    expect(screen.getByText('本地存储')).toBeInTheDocument()
    expect(screen.getByText('钥匙串加密')).toBeInTheDocument()
    expect(screen.getByText('AI 原生协同')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '开始使用' }))

    // Act 2: Inline AddAccountFlow (no modal dialog, live preview updates)
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
    await addManualAccountInline('hello@example.com', '工作主箱')

    // Act 3: Automatically advances to AI step without opening AccountsDialog, showing live sync pill
    expect(await screen.findByRole('heading', { level: 2, name: '点亮 MailX 的 AI 能力' })).toBeInTheDocument()
    expect(screen.queryByRole('dialog', { name: '邮箱账号' })).not.toBeInTheDocument()
    expect(screen.getByText(/已连接 hello@example\.com/)).toBeInTheDocument()

    // Connect a built-in AI provider (preset collapses name & URL, exposes API key upfront)
    await userEvent.click(await screen.findByRole('option', { name: /OpenAI/ }))
    expect(screen.queryByLabelText('名称')).not.toBeInTheDocument()
    await userEvent.type(await screen.findByLabelText('API 密钥'), 'sk-onboarding')
    await userEvent.click(screen.getByRole('button', { name: '连接' }))

    // Model selection + inline consent + unchecked-by-default AI translation checkbox
    const translateCheckbox = await screen.findByRole('checkbox', { name: '同时将该模型用于邮件翻译' })
    expect(translateCheckbox).not.toBeChecked()
    await userEvent.click(translateCheckbox)
    expect(translateCheckbox).toBeChecked()

    await userEvent.click(screen.getByRole('button', { name: '启用 AI 并进入 MailX' }))
    await waitFor(() => expect(grantConsent).toHaveBeenCalledOnce())

    // Curtain-call finale echoes the connected mailbox and AI assistant and waits for user entry
    expect(await screen.findByRole('heading', { level: 1, name: '一切就绪，祝你使用愉快' })).toBeInTheDocument()
    expect(screen.getByText('hello@example.com 已连接')).toBeInTheDocument()
    expect(screen.getByText('OpenAI 助手已就绪')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '轻点任意处，进入 MailX' })).toBeInTheDocument()
    expect(localStorage.getItem(ONBOARDING_COMPLETED_KEY)).toBe('1')

    // Pressing Enter glides smoothly into the workbench on Now page
    await userEvent.keyboard('{Enter}')
    expect(await screen.findByRole('navigation', { name: '邮箱导航' })).toBeInTheDocument()
    expect(screen.queryByRole('heading', { level: 1, name: '一切就绪，祝你使用愉快' })).not.toBeInTheDocument()
    const latest = await client.getSettings()
    expect(latest.settings.translation.provider).toBe('ai')
    expect(latest.settings.translation.consentedProvider).toBe('ai')
  }, 15000)

  it('allows skipping AI, shows mail-only finale with click-anywhere entry, Now prompt & Cmd/Ctrl+J quick setup', async () => {
    const client = createMockClient({ seed: 'empty' })
    renderWorkbench(client)

    await userEvent.click(await screen.findByRole('button', { name: '开始使用' }))
    await addManualAccountInline('skip@example.com', '日常邮箱')
    await screen.findByRole('heading', { level: 2, name: '点亮 MailX 的 AI 能力' })
    await userEvent.click(screen.getByRole('button', { name: '稍后配置，先看邮件' }))

    // Mail-only curtain-call finale waits for clicking anywhere on screen
    const finaleHeading = await screen.findByRole('heading', { level: 1, name: '一切就绪，祝你使用愉快' })
    expect(screen.getByText('skip@example.com 已连接')).toBeInTheDocument()
    expect(screen.queryByText(/助手已就绪/)).not.toBeInTheDocument()
    await userEvent.click(finaleHeading)

    // Lands on Now page with gentle dismissible AI prompt strip
    expect(await screen.findByText('连接 AI 模型后，可在此直接提问并生成收件简报')).toBeInTheDocument()

    // Cmd/Ctrl+J opens the quick AI setup dialog even when no model is configured yet
    act(() => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'j', code: 'KeyJ', ctrlKey: true, bubbles: true })) })
    const quickDialog = await screen.findByRole('dialog', { name: '添加服务商' })
    expect(quickDialog).toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '添加服务商' })).not.toBeInTheDocument())

    // Command palette offers "连接 AI" while unconfigured (not "问 AI")
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    const palette = await screen.findByRole('dialog')
    expect(within(palette).getByRole('option', { name: '连接 AI' })).toBeInTheDocument()
    expect(within(palette).queryByRole('option', { name: '问 AI' })).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')

    // Dismissing the Now prompt hides it and persists across visits
    await userEvent.click(screen.getByRole('button', { name: '不再提示' }))
    expect(screen.queryByText('连接 AI 模型后，可在此直接提问并生成收件简报')).not.toBeInTheDocument()
    expect(localStorage.getItem(NOW_AI_PROMPT_DISMISSED_KEY)).toBe('1')
  }, 15000)

  it('replays the welcome guide from Settings → About and lets existing users exit back to mail', async () => {
    const client = createMockClient()
    renderWorkbench(client)
    await screen.findByRole('list', { name: '邮件列表' })

    await userEvent.click(screen.getByRole('button', { name: '设置' }))
    const dialog = await screen.findByRole('dialog', { name: '设置' })
    await userEvent.click(within(dialog).getByRole('button', { name: '关于' }))
    await userEvent.click(await within(dialog).findByRole('button', { name: /重新体验欢迎引导/ }))

    expect(await screen.findByRole('heading', { level: 1, name: '欢迎使用 MailX' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '开始使用' }))
    expect(await screen.findByText('已连接 2 个邮箱')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '返回邮件' }))
    expect(await screen.findByRole('list', { name: '邮件列表' })).toBeInTheDocument()
  }, 15000)

  it('bypasses the curtain-call finale when prefers-reduced-motion is enabled', async () => {
    vi.spyOn(window, 'matchMedia').mockImplementation((query: string) => ({
      matches: query === '(prefers-reduced-motion: reduce)',
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    } as MediaQueryList))

    const client = createMockClient({ seed: 'empty' })
    renderWorkbench(client)

    await userEvent.click(await screen.findByRole('button', { name: '开始使用' }))
    await addManualAccountInline('calm@example.com', '静音邮箱')
    await screen.findByRole('heading', { level: 2, name: '点亮 MailX 的 AI 能力' })
    await userEvent.click(screen.getByRole('button', { name: '稍后配置，先看邮件' }))

    expect(await screen.findByRole('navigation', { name: '邮箱导航' })).toBeInTheDocument()
    expect(screen.queryByRole('heading', { level: 1, name: '一切就绪，祝你使用愉快' })).not.toBeInTheDocument()
  }, 15000)

  it('lets fresh users jump directly from onboarding account step to Settings → Sync & Backup', async () => {
    const client = createMockClient({ seed: 'empty' })
    renderWorkbench(client)

    await userEvent.click(await screen.findByRole('button', { name: '开始使用' }))
    const syncTrigger = await screen.findByTestId('onboarding-connect-sync-trigger')
    expect(syncTrigger).toHaveTextContent('连接云端同步库')

    await userEvent.click(syncTrigger)
    const dialog = await screen.findByRole('dialog', { name: '设置' })
    expect(await within(dialog).findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
  }, 15000)
})
