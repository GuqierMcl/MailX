import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Template, TemplatesState } from '@/generated/accounts'
import { SettingsDialog } from './settings-dialog'

afterEach(() => {
  vi.doUnmock('./template-dialog')
  vi.restoreAllMocks()
})

const weekly: Template = {
  id: '11111111-1111-4111-8111-111111111111', name: '周报', subject: '本周进展', to: [], cc: [], bcc: [], bodyHtml: '<p>本周完成：</p>', bodyText: '本周完成：',
  images: [], attachments: [], variables: [], createdAt: 't', updatedAt: 't',
}

function renderCompose(state: TemplatesState, accounts: Account[] = [exampleAccount()]) {
  const client = testClient(accounts)
  let current = state
  client.listTemplates.mockImplementation(async () => current)
  client.setDefaultTemplate.mockImplementation(async ({ kind, templateId }) => {
    current = { ...current, defaults: [...current.defaults.filter((item) => item.kind !== kind), ...(templateId ? [{ kind, templateId }] : [])] }
    return current
  })
  client.setAccountDefaultTemplate.mockImplementation(async (request) => {
    current = { ...current, accountDefaults: [...current.accountDefaults, request] }
    return current
  })
  render(<SettingsDialog client={client} target={{ section: 'compose' }} onClose={vi.fn()} />)
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

describe('templates settings', () => {
  it('invites creating the first template', async () => {
    const { client, dialog } = renderCompose({ templates: [], defaults: [], accountDefaults: [] })
    expect(await within(dialog).findByText(/还没有模板/)).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '新建模板' }))
    const editor = await screen.findByRole('dialog', { name: '新建模板' })
    expect(within(editor).getByText('只用于新邮件，回复和转发保留原主题。')).toBeInTheDocument()
    await userEvent.click(within(editor).getByRole('button', { name: '保存' }))
    expect(within(editor).getByText('请输入模板名称。')).toBeInTheDocument()
    await userEvent.type(within(editor).getByRole('textbox', { name: '名称' }), '周报')
    await userEvent.type(within(editor).getByRole('textbox', { name: '主题' }), ' 本周进展 ')
    await userEvent.click(within(editor).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalledWith(expect.objectContaining({ id: null, name: '周报', subject: '本周进展' })))
  })

  it('lists templates with their defaults and sets one per kind via list action or direct dropdowns', async () => {
    const { client, dialog } = renderCompose({ templates: [weekly], defaults: [{ kind: 'new', templateId: weekly.id }], accountDefaults: [] })
    const list = await within(dialog).findByRole('list', { name: '模板' })
    const row = (await within(list).findByText('周报')).closest('li') as HTMLElement
    expect(row).toHaveTextContent('默认用于新邮件')
    expect(row).toHaveTextContent('主题：本周进展 · 本周完成：')
    // Always-visible global default template dropdowns reflect and update defaults.
    expect(within(dialog).getByRole('combobox', { name: '新邮件' })).toHaveTextContent('周报')
    expect(within(dialog).getByRole('combobox', { name: '转发' })).toHaveTextContent('不使用模板')
    await userEvent.click(within(dialog).getByRole('combobox', { name: '转发' }))
    await userEvent.click(await screen.findByRole('option', { name: '周报' }))
    await waitFor(() => expect(client.setDefaultTemplate).toHaveBeenCalledWith({ kind: 'forward', templateId: weekly.id }))

    await userEvent.click(within(row).getByRole('button', { name: '设为默认' }))
    await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '回复和回复全部' }))
    await waitFor(() => expect(client.setDefaultTemplate).toHaveBeenCalledWith({ kind: 'reply', templateId: weekly.id }))
    await waitFor(() => expect(row).toHaveTextContent('默认用于新邮件、回复、转发'))
    // One mailbox: the defaults above say everything.
    expect(within(dialog).queryByText('各邮箱模板')).not.toBeInTheDocument()
  })

  it('edits and previews preset To, Cc, and Bcc recipients on a template with contact suggestions', async () => {
    const autoCc: Template = {
      ...weekly,
      id: '22222222-2222-4222-8222-222222222222',
      name: '自动抄送谢总',
      cc: [{ name: '谢总', address: 'xie@corp.test' }],
      bcc: [{ name: null, address: 'audit@corp.test' }],
    }
    const { client, dialog } = renderCompose({ templates: [autoCc], defaults: [], accountDefaults: [] })
    client.suggestContacts.mockResolvedValue([{ name: '王总', address: 'wang@corp.test', isSaved: true }])
    const list = await within(dialog).findByRole('list', { name: '模板' })
    const row = (await within(list).findByText('自动抄送谢总')).closest('li') as HTMLElement
    expect(row).toHaveTextContent('抄送：谢总 · 密送：audit@corp.test')

    await userEvent.click(within(dialog).getByRole('button', { name: '新建模板' }))
    const editor = await screen.findByRole('dialog', { name: '新建模板' })
    await userEvent.type(within(editor).getByRole('textbox', { name: '名称' }), '自动抄送')
    await userEvent.click(within(editor).getByRole('button', { name: '预设收件人 / 抄送 / 密送' }))
    const ccInput = within(editor).getByRole('combobox', { name: '抄送' })
    await userEvent.type(ccInput, 'wang')
    expect(await within(editor).findByRole('option')).toBeInTheDocument()
    // Pressing Escape dismisses only the suggestion listbox, keeping the modal TemplateDialog open.
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(within(editor).queryByRole('option')).not.toBeInTheDocument())
    expect(screen.getByRole('dialog', { name: '新建模板' })).toBeInTheDocument()
    await userEvent.clear(ccInput)
    await userEvent.type(ccInput, 'wang')
    const option = await within(editor).findByRole('option')
    await userEvent.click(option)
    const bccInput = within(editor).getByRole('combobox', { name: '密送' })
    await userEvent.type(bccInput, 'audit@corp.test')
    await userEvent.click(within(editor).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalledWith(expect.objectContaining({
      name: '自动抄送',
      to: [],
      cc: [{ name: '王总', address: 'wang@corp.test' }],
      bcc: [{ name: null, address: 'audit@corp.test' }],
    })))
  })

  it('lets each mailbox choose its own template per kind', async () => {
    const work = exampleAccount()
    const home = exampleAccount({ id: '33333333-3333-4333-8333-333333333333', displayName: '个人邮箱', emailAddress: 'me@example.org' })
    const { client, dialog } = renderCompose({ templates: [weekly], defaults: [{ kind: 'reply', templateId: weekly.id }], accountDefaults: [] }, [work, home])
    expect(await within(dialog).findByText('各邮箱模板')).toBeInTheDocument()
    await userEvent.click(within(dialog).getAllByRole('button', { name: '设置' })[0])
    const editor = await screen.findByRole('dialog', { name: /的模板$/ })
    expect(within(editor).getByRole('combobox', { name: '回复' })).toHaveTextContent('跟随默认（周报）')
    expect(within(editor).getByRole('combobox', { name: '回复全部' })).toHaveTextContent('与回复相同（周报）')
    await userEvent.click(within(editor).getByRole('combobox', { name: '转发' }))
    await userEvent.click(await screen.findByRole('option', { name: '周报' }))
    await waitFor(() => expect(client.setAccountDefaultTemplate).toHaveBeenCalledWith(expect.objectContaining({ kind: 'forward', selection: { mode: 'specific', templateId: weekly.id } })))
  })

  it('isolates a TemplateDialog chunk load failure inside TemplatesSection and retries on recovery', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    vi.resetModules()
    vi.doMock('./template-dialog', () => {
      throw new Error('Template editor chunk unavailable')
    })
    const { SettingsDialog: FreshSettingsDialog } = await import('./settings-dialog')

    const client = testClient([exampleAccount()])
    client.listTemplates.mockResolvedValue({ templates: [weekly], defaults: [], accountDefaults: [] })

    render(<FreshSettingsDialog client={client} target={{ section: 'compose' }} onClose={vi.fn()} />)
    const settingsDialog = screen.getByRole('dialog', { name: '设置' })
    expect(await within(settingsDialog).findByText('周报')).toBeInTheDocument()

    await userEvent.click(within(settingsDialog).getByRole('button', { name: '新建模板' }))

    expect(await within(settingsDialog).findByRole('alert')).toHaveTextContent('编辑器加载失败')
    expect(client.reportUiFailure).toHaveBeenCalledWith('app')
    expect(within(settingsDialog).getByText('周报')).toBeInTheDocument()
    expect(within(settingsDialog).queryByText('无法显示此设置页')).not.toBeInTheDocument()
    expect(screen.queryByRole('dialog', { name: '新建模板' })).not.toBeInTheDocument()

    vi.doUnmock('./template-dialog')
    await userEvent.click(within(settingsDialog).getByRole('button', { name: '新建模板' }))

    const editorDialog = await screen.findByRole('dialog', { name: '新建模板' })
    expect(within(editorDialog).getByRole('textbox', { name: '名称' })).toBeInTheDocument()
    expect(within(settingsDialog).queryByText('编辑器加载失败')).not.toBeInTheDocument()
  })
})
