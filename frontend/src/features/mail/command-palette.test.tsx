import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { withEnglishServerFolders } from '@/test/sidebar'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

async function openPalette(client = createMockClient()) {
  render(withTitleBar(<Workbench client={client} />))
  await screen.findByRole('list', { name: '邮件列表' })
  await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
  const input = await screen.findByRole('combobox')
  return { client, input, palette: screen.getByRole('dialog') }
}

describe('command palette', () => {
  it('groups mailbox jumps by the saved account display order', async () => {
    const client = createMockClient()
    const [work, home] = await client.listAccounts()
    await client.updateSettings({ layout: { accountOrder: [home.id, work.id] } })
    const { palette } = await openPalette(client)
    const jumps = within(palette).getAllByRole('option').map((option) => option.textContent ?? '')
      .filter((label) => label.includes(' · '))
    expect(jumps[0]).toBe('个人邮箱 · 收件箱')
    expect(jumps.indexOf('工作邮箱 · 收件箱')).toBeGreaterThan(jumps.indexOf('个人邮箱 · 旅行'))
  })

  it('opens from the title bar with jump targets and commands, and closes on Escape', async () => {
    const { palette } = await openPalette()
    expect(within(palette).getByText('跳转')).toBeInTheDocument()
    expect(within(palette).getByText('命令')).toBeInTheDocument()
    expect(within(palette).getByRole('option', { name: '收件箱' })).toBeInTheDocument()
    expect(within(palette).getByRole('option', { name: '打开设置' })).toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('opens General from the settings command on desktop', async () => {
    const { palette } = await openPalette()
    await userEvent.click(within(palette).getByRole('option', { name: '打开设置' }))
    const dialog = await screen.findByRole('dialog', { name: '设置' })
    expect(within(dialog).getByRole('heading', { name: '通用' })).toBeInTheDocument()
    expect(within(dialog).queryByRole('button', { name: '账户与安全' })).not.toBeInTheDocument()
  })

  it('opens with Cmd+K and starts empty every time', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '路线图')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    await userEvent.keyboard('{Meta>}k{/Meta}')
    const reopened = await screen.findByRole('combobox')
    expect(reopened).not.toBe(input)
    expect(reopened).toHaveValue('')
  })

  it('previews matching messages and applies the search to the list on Enter', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '路线图')
    const result = await screen.findByRole('option', { name: /第三季度产品路线图评审/ })
    expect(result).toBeInTheDocument()
    // The list stays untouched while the palette previews.
    expect(within(screen.getByRole('list', { name: '邮件列表', hidden: true })).getAllByRole('listitem', { hidden: true }).length).toBeGreaterThan(1)
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    await waitFor(() => expect(within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')).toHaveLength(1))
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('路线图')
  })

  it('selects an exact localized switch command over mail search and longer profile names', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const profiles = ['QA 10', 'QA 1'].map((name, i) => ({
      id: `qa-${i}`, name, color: '#1d4ed8', accountIds: [account.id], defaultSenderAccountId: null,
    }))
    await client.updateSettings({ profiles: { profiles } })
    const { input, palette } = await openPalette(client)
    await userEvent.type(input, 'QA 1')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName(/搜索「QA 1」/)
    await userEvent.clear(input)
    await userEvent.type(input, '切换到qa 1')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName('切换到QA 1')
    expect(within(palette).getByRole('option', { name: '切换到QA 10' })).toBeInTheDocument()
    await userEvent.keyboard('{Enter}')
    await waitFor(async () => expect((await client.getSettings()).settings.profiles.activeProfileId).toBe(profiles[1].id))
  })

  it('returns to mail search when an exact switch command is edited into a partial match', async () => {
    const { input, palette } = await openPalette()
    await userEvent.type(input, '切换到全部账号')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName('切换到全部账号')
    await userEvent.keyboard('{Backspace}')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName(/搜索「切换到全部账」/)
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('切换到全部账'))
  })

  it('lets the user search for the literal switch command instead', async () => {
    const { input, palette } = await openPalette()
    await userEvent.type(input, '切换到全部账号')
    await userEvent.keyboard('{ArrowDown}')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName(/搜索「切换到全部账号」/)
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('切换到全部账号'))
  })

  it('opens a previewed message with the search applied', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '路线图')
    await userEvent.click(await screen.findByRole('option', { name: /第三季度产品路线图评审/ }))
    expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
  })

  it('previews the combined search and opens the message with both conditions applied', async () => {
    const client = createMockClient()
    const list = vi.spyOn(client, 'listEmails')
    const { input, palette } = await openPalette(client)
    await userEvent.type(input, '路线图 最近7天')
    const [combined, literal] = within(palette).getAllByRole('option')
    expect(combined).toHaveTextContent('在 收件箱 中搜索「最近 7 天 · 路线图」')
    expect(literal).toHaveTextContent('在 收件箱 中搜索「路线图 最近7天」')
    const preview = await within(palette).findByRole('option', { name: /第三季度产品路线图评审/ })
    expect(list).toHaveBeenCalledWith(expect.objectContaining({
      text: '路线图', receivedAfter: expect.any(String), receivedBefore: expect.any(String), limit: 8, archive: 'include',
    }))
    await userEvent.click(preview)
    expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
    const trigger = screen.getByRole('button', { name: '搜索邮件' })
    expect(trigger).toHaveTextContent('路线图')
    expect(trigger).toHaveTextContent('最近 7 天')
    expect(trigger).toHaveAccessibleDescription('最近 7 天 · 路线图')
  })

  it('retains draft tokens for literal date expressions and offers a single search for ordinary words', async () => {
    const client = createMockClient()
    const list = vi.spyOn(client, 'listEmails')
    const { input } = await openPalette(client)
    await userEvent.type(input, '路线图 最近7天{Enter}')
    await userEvent.click(await screen.findByRole('button', { name: '搜索邮件' }))
    const next = await screen.findByRole('combobox')
    await userEvent.type(next, '附件')
    expect(screen.getAllByRole('option', { name: /在 收件箱 中搜索/ })).toHaveLength(1)
    await userEvent.clear(next)
    await userEvent.type(next, '今天')
    const [structured, literal] = screen.getAllByRole('option')
    expect(structured).toHaveTextContent('今天 · 路线图')
    expect(literal).toHaveTextContent('最近 7 天 · 路线图 今天')
    await userEvent.click(literal)
    await waitFor(() => expect(list).toHaveBeenCalledWith(expect.objectContaining({
      text: '路线图 今天', receivedAfter: expect.any(String), receivedBefore: expect.any(String),
    })))
    expect(await screen.findByRole('button', { name: '搜索邮件' })).toHaveAccessibleDescription('最近 7 天 · 路线图 今天')
  })

  it('disables a literal option whose existing and typed keywords together exceed the limit', async () => {
    const { input } = await openPalette()
    fireEvent.change(input, { target: { value: 'x'.repeat(255) } })
    await userEvent.keyboard('{Enter}')
    await userEvent.click(await screen.findByRole('button', { name: '搜索邮件' }))
    await userEvent.type(await screen.findByRole('combobox'), '今天')
    const [structured, literal] = screen.getAllByRole('option')
    expect(structured).not.toHaveAttribute('aria-disabled', 'true')
    expect(literal).toHaveAttribute('aria-disabled', 'true')
  })

  it('allows clicking a visible previewed message immediately even while a refined search query is still in flight', async () => {
    const client = createMockClient()
    const listEmails = client.listEmails.bind(client)
    let release!: () => void
    const gate = new Promise<void>((resolve) => { release = resolve })
    vi.spyOn(client, 'listEmails').mockImplementation(async (query) => {
      if (query.text === '评审' && query.limit === 8) await gate
      return listEmails(query)
    })
    try {
      const { input } = await openPalette(client)
      await userEvent.type(input, '路线图')
      const preview = { name: /第三季度产品路线图评审/ }
      await screen.findByRole('option', preview)
      fireEvent.change(input, { target: { value: '评审' } })
      await waitFor(() => expect(screen.getByRole('option', preview)).toHaveClass('opacity-60'))
      expect(screen.getByRole('option', preview)).not.toHaveAttribute('aria-disabled', 'true')
      await userEvent.click(screen.getByRole('option', preview))
      await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
      expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
      expect(await screen.findByRole('button', { name: '搜索邮件' })).toHaveAccessibleDescription('评审')
    } finally {
      await act(async () => { release() })
    }
  })

  it('does not hijack scope or drop the first click when the pointer passes over the alternate-scope row on the way to a previewed message', async () => {
    const client = createMockClient()
    const listEmails = client.listEmails.bind(client)
    let allScopePreviewCalls = 0
    vi.spyOn(client, 'listEmails').mockImplementation(async (query) => {
      if (query.text === '路线图' && query.limit === 8 && query.folderRole == null) {
        allScopePreviewCalls += 1
      }
      return listEmails(query)
    })
    const { input, palette } = await openPalette(client)
    await userEvent.type(input, '路线图')
    const preview = await within(palette).findByRole('option', { name: /第三季度产品路线图评审/ })
    const otherScope = within(palette).getByRole('option', { name: '在 全部邮件 中搜索「路线图」' })

    // Simulate moving the pointer from the input down across the alternate-scope row to the preview item.
    fireEvent.pointerMove(otherScope)
    await userEvent.hover(otherScope)
    expect(otherScope).toHaveAttribute('aria-selected', 'true')
    expect(allScopePreviewCalls).toBe(0)
    expect(within(palette).getByRole('option', { name: /第三季度产品路线图评审/ })).toBe(preview)

    await userEvent.click(preview)
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { level: 1, name: '收件箱' })).toBeInTheDocument()
    expect(allScopePreviewCalls).toBe(0)
  })

  it('finds the calendar by a typed command and returns to the same text', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, 'calendar')
    await userEvent.click(await screen.findByRole('option', { name: '选择日期…' }))
    expect(screen.getByRole('button', { name: '最近 30 天' })).toBeVisible()
    await userEvent.keyboard('{Escape}')
    expect(await screen.findByRole('combobox')).toHaveValue('calendar')
  })

  it('leaves tokens and selection untouched while an IME handles Backspace and Enter', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '今天{Enter}')
    await userEvent.click(await screen.findByRole('button', { name: '搜索邮件' }))
    const next = await screen.findByRole('combobox')
    for (const ime of [{ isComposing: true }, { keyCode: 229 }]) {
      fireEvent.keyDown(next, { key: 'Backspace', ...ime })
      fireEvent.keyDown(next, { key: 'Enter', ...ime })
      expect(screen.getByRole('button', { name: '修改日期「今天」' })).toBeInTheDocument()
      expect(screen.queryByRole('option', { name: '更新搜索' })).not.toBeInTheDocument()
    }
  })

  it('keeps a date expression searchable as literal text', async () => {
    const client = createMockClient()
    const list = vi.spyOn(client, 'listEmails')
    const { input, palette } = await openPalette(client)
    await userEvent.type(input, '今天')
    const [date, literal] = within(palette).getAllByRole('option')
    expect(date).toHaveTextContent('在 收件箱 中按日期查找 · 今天')
    expect(literal).toHaveTextContent('在 收件箱 中搜索「今天」')
    await userEvent.click(literal)
    await waitFor(() => expect(list).toHaveBeenCalledWith(expect.objectContaining({
      text: '今天', receivedAfter: null, receivedBefore: null,
    })))
  })

  it('removes draft tokens one at a time and only commits on Enter', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '路线图 今天{Enter}')
    const trigger = await screen.findByRole('button', { name: '搜索邮件' })
    await userEvent.click(trigger)
    expect(await screen.findByRole('combobox')).toHaveValue('')
    await userEvent.keyboard('{Backspace}')
    expect(screen.getAllByRole('option')[0]).toHaveTextContent('更新搜索')
    expect(screen.queryByRole('button', { name: '移除「路线图」' })).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    expect(trigger).toHaveTextContent('路线图')
    await userEvent.click(trigger)
    await userEvent.click(await screen.findByRole('button', { name: '移除「今天」' }))
    expect(screen.getByRole('option', { name: '更新搜索' })).toHaveAttribute('aria-selected', 'true')
    expect(screen.getByRole('combobox')).toHaveFocus()
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(trigger).toHaveTextContent('路线图')
    expect(trigger).not.toHaveTextContent('今天')
    await userEvent.click(trigger)
    await screen.findByRole('combobox')
    await userEvent.keyboard('{Backspace}{Enter}')
    await waitFor(() => expect(trigger).toHaveTextContent('在 收件箱 中搜索'))
  })

  it('edits an applied date in the calendar, backs out with Escape and applies a rolling preset', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '路线图{Enter}')
    const trigger = await screen.findByRole('button', { name: '搜索邮件' })
    await userEvent.click(trigger)
    await userEvent.click(await screen.findByRole('option', { name: '今天' }))
    expect(trigger).toHaveTextContent('今天')
    expect(trigger).toHaveTextContent('路线图')
    await userEvent.click(trigger)
    await userEvent.click(await screen.findByRole('button', { name: '修改日期「今天」' }))
    expect(screen.queryByRole('combobox')).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    expect(await screen.findByRole('combobox')).toHaveFocus()
    await userEvent.click(screen.getByRole('option', { name: '选择日期…' }))
    await userEvent.click(await screen.findByRole('button', { name: '最近 30 天' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(trigger).toHaveTextContent('最近 30 天')
    expect(trigger).toHaveTextContent('路线图')
  })

  it('offers the same views as the top of the sidebar, before the folders', async () => {
    const { palette } = await openPalette()
    const jumps = within(palette).getAllByRole('option').map((option) => option.textContent ?? '')
    const views = ['此刻', '收件箱', '未读', '星标', '草稿', '已发送', '已归档', '垃圾邮件', '已删除']
    expect(jumps.filter((label) => views.includes(label))).toEqual(views)
    expect(jumps.indexOf('已删除')).toBeLessThan(jumps.findIndex((label) => label.includes(' · ')))
    // The server's archive folder, apart from the local archive.
    expect(jumps).toContain('工作邮箱 · 归档')
  })

  it('finds a server archive folder by its server name as well as its label', async () => {
    const { input } = await openPalette(withEnglishServerFolders(createMockClient()))
    for (const query of ['Archive', '归档']) {
      await userEvent.clear(input)
      await userEvent.type(input, query)
      expect(await screen.findByRole('option', { name: '工作邮箱 · 归档' })).toBeInTheDocument()
    }
  })

  it('jumps to the Now page', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '此刻')
    await userEvent.click(await screen.findByRole('option', { name: '此刻' }))
    await waitFor(() => expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument())
    expect(within(screen.getByRole('navigation', { name: '邮箱导航' })).getByRole('button', { name: '此刻' })).toHaveAttribute('data-active')
  })

  it('has no 问 AI command while the assistant is not usable', async () => {
    const { palette } = await openPalette()
    expect(within(palette).getByRole('option', { name: '打开设置' })).toBeInTheDocument()
    expect(within(palette).queryByRole('option', { name: '问 AI' })).not.toBeInTheDocument()
  })

  it('offers 问 AI once a model is set, and it opens the Now page with the input focused', async () => {
    const client = createMockClient()
    const saved = await client.aiSaveConnection({ id: null, providerId: 'openai', name: 'OpenAI', protocol: 'openaiCompatible', baseUrl: 'https://api.openai.com/v1', useProxy: false, apiKey: 'sk-test', verify: false })
    await client.aiSetDefaultModel({ connectionId: saved.connectionId, modelId: 'large-1', name: 'Large 1', contextLength: null, outputLength: null })
    await openPalette(client)
    await userEvent.click(await screen.findByRole('option', { name: '问 AI' }))
    expect(await screen.findByRole('textbox', { name: '问问你的邮件' })).toBeInTheDocument()
    await waitFor(() => expect(screen.getByRole('textbox', { name: '问问你的邮件' })).toHaveFocus())
  })

  it('jumps to starred mail across accounts', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '星标')
    await userEvent.click(await screen.findByRole('option', { name: '星标' }))
    expect(await screen.findByRole('heading', { name: '星标' })).toBeInTheDocument()
  })

  it('jumps to a mailbox', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, '已发送')
    await userEvent.click(await screen.findByRole('option', { name: /工作邮箱 · 已发送/ }))
    expect(await screen.findByRole('heading', { name: '已发送' })).toBeInTheDocument()
  })

  it('runs commands: switching appearance and clearing an applied search', async () => {
    const { client, input } = await openPalette()
    await userEvent.type(input, '深色')
    await userEvent.click(await screen.findByRole('option', { name: '外观：深色' }))
    await waitFor(async () => expect((await client.getSettings()).settings.appearance.theme).toBe('dark'))

    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.type(await screen.findByRole('combobox'), '路线图{Enter}')
    await waitFor(() => expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('路线图'))
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: /清除搜索/ }))
    await waitFor(() => expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('在 收件箱 中搜索'))
  })

  it('offers 写邮件 as a command and opens a composer for a new draft', async () => {
    const { client, input } = await openPalette()
    const opened = vi.spyOn(client, 'openComposer')
    expect(within(screen.getByRole('dialog')).getByRole('option', { name: '写邮件' })).toBeInTheDocument()
    await userEvent.type(input, '写邮')
    await userEvent.click(await screen.findByRole('option', { name: '写邮件' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    // The new draft is blank, so it is not listed, but its composer opens as fresh.
    await waitFor(() => expect(opened).toHaveBeenCalledWith(expect.any(String), true))
  })

  it('says so when nothing matches', async () => {
    const { input } = await openPalette()
    await userEvent.type(input, 'zzzzqqqq')
    expect(await screen.findByText('没有匹配的邮件、邮箱或命令')).toBeInTheDocument()
  })

  it('offers a dynamic update command when UpdaterProvider is mounted', async () => {
    const client = createMockClient()
    const checkSpy = vi.spyOn(client, 'checkForUpdates').mockResolvedValue({ canInstall: true, phase: 'idle' })
    vi.spyOn(client, 'getUpdateState').mockResolvedValue({ canInstall: true, phase: 'idle' })
    render(withTitleBar(<UpdaterProvider client={client}><Workbench client={client} /></UpdaterProvider>))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    const input = await screen.findByRole('combobox')
    await userEvent.type(input, '更新')
    await userEvent.click(await screen.findByRole('option', { name: '检查更新' }))
    await waitFor(() => expect(checkSpy).toHaveBeenCalledOnce())
  })

  it('highlights matched keywords inside live mail preview rows in the command palette', async () => {
    const { input, palette } = await openPalette()
    await userEvent.type(input, '路线图')
    await waitFor(() => {
      const marks = [...palette.querySelectorAll('mark')].map((node) => node.textContent)
      expect(marks).toContain('路线图')
    })
  })

  it('jumps to a pinned folder by its custom alias', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const folders = await client.listFolders(accounts[0]!.id)
    const target = folders.find((f) => f.role === 'other' && f.selectable) ?? folders.find((f) => f.selectable)!
    await client.setFolderPreferences({ folderId: target.id, pinned: true, pinnedAlias: 'VIP简报' })

    const { input, palette } = await openPalette(client)
    await userEvent.type(input, 'VIP简报')
    const option = await within(palette).findByRole('option', { name: /已置顶.*VIP简报/ })
    await userEvent.click(option)
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('opens the visual advanced search panel from the title-bar filter button and submits structured filters', async () => {
    const client = createMockClient()
    const listSpy = vi.spyOn(client, 'listEmails')
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })

    await userEvent.click(screen.getByRole('button', { name: '高级搜索' }))
    const form = await screen.findByRole('form', { name: '高级搜索' })

    await userEvent.type(within(form).getByLabelText('发件人'), 'github')
    await userEvent.type(within(form).getByLabelText('主题'), '路线图')
    await userEvent.type(within(form).getByLabelText('附件名称'), 'pdf')
    await userEvent.click(within(form).getByRole('button', { name: '包含附件' }))
    await userEvent.click(within(form).getByRole('button', { name: '仅未读' }))
    await userEvent.click(within(form).getByRole('button', { name: '搜索' }))

    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    await waitFor(() => {
      expect(listSpy).toHaveBeenCalledWith(expect.objectContaining({
        fromQuery: 'github',
        subjectQuery: '路线图',
        attachmentQuery: 'pdf',
        hasAttachment: true,
        unread: true,
      }))
    })

    // Title-bar search button collapses excess active filters into an overflow pill without clipping.
    const searchBtn = screen.getByRole('button', { name: '搜索邮件' })
    expect(searchBtn).toHaveTextContent('发件人: github')
    expect(searchBtn).toHaveTextContent('+3 项筛选')

    // Clear button resets all filters in one click.
    await userEvent.click(screen.getByRole('button', { name: '清除搜索' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('在 收件箱 中搜索'))
  })

  it('parses bilingual inline operators with literal fallback and live trailing from: contact suggestions', async () => {
    const client = createMockClient()
    await client.upsertContact({
      displayName: '林晓',
      emails: [{ address: 'linxiao@example.com', label: '', isPrimary: true }],
      company: 'Acme',
      title: '',
      phone: '',
      notes: '',
      isStarred: false,
      groupIds: [],
    })
    const listSpy = vi.spyOn(client, 'listEmails')
    const { input, palette } = await openPalette(client)

    // Typing `发件人:林` offers live contact autocomplete that commits a token and keeps the palette open.
    await userEvent.type(input, '发件人:林')
    const contactOption = await within(palette).findByRole('option', { name: /发件人：林晓/ })
    await userEvent.click(contactOption)
    expect(screen.getByRole('dialog')).toBeInTheDocument()
    expect(within(palette).getByText('发件人: linxiao@example.com')).toBeInTheDocument()

    // Combining inline subject + attachment flag offers both structured and literal search options.
    await userEvent.type(input, '主题:合同 有附件')
    const structuredOption = await within(palette).findByRole('option', { name: /在 收件箱 中搜索.*主题: 合同 · 有附件/ })
    expect(structuredOption).toBeInTheDocument()
    expect(within(palette).getByRole('option', { name: /主题:合同 有附件/ })).toBeInTheDocument()
    await userEvent.click(structuredOption)

    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    await waitFor(() => {
      expect(listSpy).toHaveBeenCalledWith(expect.objectContaining({
        fromQuery: 'linxiao@example.com',
        subjectQuery: '合同',
        hasAttachment: true,
      }))
    })
  })
})
