import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Template, TemplatesState } from '@/generated/accounts'
import { SettingsDialog } from './settings-dialog'

const weekly: Template = {
  id: '11111111-1111-4111-8111-111111111111', name: '周报', subject: '本周进展', bodyHtml: '<p>本周完成：</p>', bodyText: '本周完成：',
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

  it('lists templates with their defaults and sets one per kind', async () => {
    const { client, dialog } = renderCompose({ templates: [weekly], defaults: [{ kind: 'new', templateId: weekly.id }], accountDefaults: [] })
    const row = (await within(dialog).findByText('周报')).closest('li') as HTMLElement
    expect(row).toHaveTextContent('默认用于新邮件')
    expect(row).toHaveTextContent('主题：本周进展 · 本周完成：')
    await userEvent.click(within(row).getByRole('button', { name: '设为默认' }))
    await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '回复和回复全部' }))
    await waitFor(() => expect(client.setDefaultTemplate).toHaveBeenCalledWith({ kind: 'reply', templateId: weekly.id }))
    await waitFor(() => expect(row).toHaveTextContent('默认用于新邮件、回复'))
    // One mailbox: the defaults above say everything.
    expect(within(dialog).queryByText('各邮箱模板')).not.toBeInTheDocument()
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
})
