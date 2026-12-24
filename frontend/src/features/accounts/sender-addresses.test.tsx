import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { Folder, IdentitySuggestion, SenderIdentity } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { exampleAccount, testClient } from './test-fixtures'
import { SenderAddresses } from './sender-addresses'

const account = exampleAccount({ senderName: '林薇' })
const primary: SenderIdentity = {
  id: null, accountId: account.id, address: account.emailAddress, senderName: '林薇', replyTo: null,
  signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, smtp: null, sentFolder: null, template: [], bcc: [], isWildcard: false, hidden: false, isPrimary: true, isDefault: true,
}
const sales: SenderIdentity = {
  ...primary, id: 'alias-1', address: 'sales@example.com', senderName: null, replyTo: 'team@example.com', isPrimary: false, isDefault: false,
}

function setup(identities: SenderIdentity[] = [primary, sales], suggestions: IdentitySuggestion[] | Error = []) {
  const client = testClient([account])
  client.listIdentities.mockResolvedValue(identities)
  if (suggestions instanceof Error) client.listIdentitySuggestions.mockRejectedValue(suggestions)
  else client.listIdentitySuggestions.mockResolvedValue(suggestions)
  render(<SenderAddresses client={client} account={account} />)
  return client
}

describe('sending addresses', () => {
  it('lists the main address first, then aliases with what replies use', async () => {
    setup()
    const list = await screen.findByRole('list')
    await waitFor(() => expect(within(list).getAllByRole('listitem')).toHaveLength(2))
    const [first, second] = within(list).getAllByRole('listitem')
    expect(first).toHaveTextContent('work@example.com默认林薇 · 主地址')
    expect(second).toHaveTextContent('sales@example.com林薇 · 回复到 team@example.com')
    // The main address belongs to the account.
    expect(within(first).queryByRole('button', { name: /删除/ })).not.toBeInTheDocument()
  })

  it('adds an alias with its options and reports a refused address beside the field', async () => {
    const client = setup([primary])
    client.saveIdentity.mockRejectedValueOnce(new MailxClientError({ code: 'validation', message: 'x', field: 'address' }))
    client.saveIdentity.mockResolvedValueOnce([primary, sales])
    await userEvent.click(await screen.findByRole('button', { name: '添加别名' }))
    const dialog = await screen.findByRole('dialog', { name: '添加别名' })
    await userEvent.type(within(dialog).getByLabelText('邮箱地址'), 'sales@other.example')
    expect(within(dialog).getByText(/不是同一个域名/)).toBeInTheDocument()
    await userEvent.type(within(dialog).getByLabelText('回复地址'), 'team@example.com')
    await userEvent.click(within(dialog).getByRole('switch'))
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(await within(dialog).findByText('邮箱地址无效，或已经添加过')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '添加别名' })).not.toBeInTheDocument())
    expect(client.saveIdentity).toHaveBeenLastCalledWith({
      accountId: account.id, id: undefined, address: 'sales@other.example', senderName: undefined, replyTo: 'team@example.com',
      bcc: [], signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, template: [
        { kind: 'new', selection: { mode: 'followDefault' } },
        { kind: 'reply', selection: { mode: 'followDefault' } },
        { kind: 'replyAll', selection: { mode: 'followDefault' } },
        { kind: 'forward', selection: { mode: 'followDefault' } },
      ], hidden: true,
    })
  })

  it('sets separate new-mail and reply/forward signatures for an alias', async () => {
    const client = setup([primary])
    client.listSignatures.mockResolvedValue({
      signatures: [
        { id: 'sig-full', name: '完整签名', bodyHtml: '<p>Full</p>', bodyText: 'Full', editorMode: 'visual', images: [], isDefault: true, createdAt: 't', updatedAt: 't' },
        { id: 'sig-short', name: '简短回复', bodyHtml: '<p>Short</p>', bodyText: 'Short', editorMode: 'visual', images: [], isDefault: false, createdAt: 't', updatedAt: 't' },
      ],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })
    await userEvent.click(await screen.findByRole('button', { name: '添加别名' }))
    const dialog = await screen.findByRole('dialog', { name: '添加别名' })
    await userEvent.type(within(dialog).getByLabelText('邮箱地址'), 'sales@example.com')
    await userEvent.click(within(dialog).getByLabelText('新邮件签名'))
    await userEvent.click(await screen.findByRole('option', { name: '完整签名' }))
    await userEvent.click(within(dialog).getByLabelText('回复 / 转发签名'))
    await userEvent.click(await screen.findByRole('option', { name: '简短回复' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveIdentity).toHaveBeenLastCalledWith(expect.objectContaining({
      address: 'sales@example.com',
      signature: { mode: 'specific', signatureId: 'sig-full' },
      replySignature: { mode: 'specific', signatureId: 'sig-short' },
    })))
  })

  it('sets a template for the address per kind of mail', async () => {
    const client = setup([primary])
    const weekly = { id: 'tpl-1', name: '周报', subject: '', to: [], cc: [], bcc: [], bodyHtml: '<p>Weekly</p>', bodyText: 'Weekly', images: [], attachments: [], variables: [], createdAt: 't', updatedAt: 't' }
    client.listTemplates.mockResolvedValue({ templates: [weekly], defaults: [], accountDefaults: [] })
    await userEvent.click(await screen.findByRole('button', { name: '添加别名' }))
    const dialog = await screen.findByRole('dialog', { name: '添加别名' })
    await userEvent.type(within(dialog).getByLabelText('邮箱地址'), 'sales@example.com')
    expect(within(dialog).getByLabelText('新邮件')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByLabelText('新邮件'))
    await userEvent.click(await screen.findByRole('option', { name: '周报' }))
    await userEvent.click(within(dialog).getByLabelText('回复全部'))
    await userEvent.click(await screen.findByRole('option', { name: '不使用模板' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveIdentity).toHaveBeenLastCalledWith(expect.objectContaining({
      address: 'sales@example.com',
      template: [
        { kind: 'new', selection: { mode: 'specific', templateId: 'tpl-1' } },
        { kind: 'reply', selection: { mode: 'followDefault' } },
        { kind: 'replyAll', selection: { mode: 'none' } },
        { kind: 'forward', selection: { mode: 'followDefault' } },
      ],
    })))
  })

  it('edits and clears the primary delivery fields without changing the account profile', async () => {
    const user = userEvent.setup()
    const client = setup([{ ...primary, bcc: ['a@example.com'], replyTo: 'team@example.com' }])
    client.saveIdentityPrimary.mockResolvedValue([primary])
    await user.click(await screen.findByRole('button', { name: '编辑 work@example.com' }))
    const dialog = within(await screen.findByRole('dialog', { name: '编辑主地址' }))
    expect(dialog.queryByLabelText('邮箱地址')).not.toBeInTheDocument()
    expect(dialog.getByRole('combobox', { name: '已发送副本' })).toBeVisible()
    expect(dialog.queryByRole('switch')).not.toBeInTheDocument()
    expect(dialog.getByLabelText('回复地址')).toHaveValue('team@example.com')
    expect(dialog.getByLabelText('自动密送')).toHaveValue('a@example.com')
    await user.clear(dialog.getByLabelText('回复地址'))
    await user.clear(dialog.getByLabelText('自动密送'))
    await user.click(dialog.getByRole('button', { name: '保存' }))
    expect(client.saveIdentityPrimary).toHaveBeenCalledWith({ accountId: account.id, replyTo: null, bcc: [] })
    expect(client.saveIdentity).not.toHaveBeenCalled()
  })

  it.each([
    { label: '回复地址', value: 'new@x', patch: { replyTo: 'new@x' } },
    { label: '自动密送', value: 'new@x', patch: { bcc: ['new@x'] } },
  ])('patches only the primary field edited ($label)', async ({ label, value, patch }) => {
    const user = userEvent.setup()
    const client = setup([{ ...primary, bcc: ['original@x'], replyTo: 'replies@x', sentFolder: 'unavailable-folder' }])
    client.saveIdentityPrimary.mockResolvedValue([primary])
    await user.click(await screen.findByRole('button', { name: '编辑 work@example.com' }))
    const dialog = within(await screen.findByRole('dialog'))
    const input = dialog.getByLabelText(label)
    await user.clear(input)
    await user.type(input, value)
    await user.click(dialog.getByRole('button', { name: '保存' }))
    expect(client.saveIdentityPrimary).toHaveBeenCalledWith({ accountId: account.id, ...patch })
  })

  it.each([primary, sales])('sets and clears the sent folder for $address', async (identity) => {
    const user = userEvent.setup()
    const initial = { ...identity, sentFolder: 'old' }
    const client = setup(identity.isPrimary ? [initial] : [primary, initial])
    const folder: Folder = {
      id: 'archive', accountId: account.id, parentId: null, name: 'Filed', role: 'archive',
      selectable: true, countsKnown: false, totalCount: 0, unreadCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }
    client.listFolders.mockResolvedValue([
      folder, { ...folder, id: 'other', accountId: 'another-account', name: 'Private' },
      { ...folder, id: 'trash', role: 'trash' }, { ...folder, id: 'junk', role: 'junk' },
      { ...folder, id: 'container', selectable: false },
    ])
    const save = identity.isPrimary ? client.saveIdentityPrimary : client.saveIdentity
    save.mockResolvedValue(identity.isPrimary ? [{ ...initial, sentFolder: folder.id }] : [primary, { ...initial, sentFolder: folder.id }])
    for (const [option, expected] of [['归档 · Filed', 'archive'], ['默认', null]]) {
      await user.click(await screen.findByRole('button', { name: `编辑 ${identity.address}` }))
      const dialog = within(await screen.findByRole('dialog'))
      await user.click(dialog.getByRole('combobox', { name: '已发送副本' }))
      expect((await screen.findAllByRole('option')).map((node) => node.textContent)).toEqual(['默认', '归档 · Filed'])
      await user.click(screen.getByRole('option', { name: option! }))
      const warning = dialog.queryByText('部分服务商还会在「已发送」中保留一份。')
      if (expected) expect(warning).toBeVisible()
      else expect(warning).not.toBeInTheDocument()
      await user.click(dialog.getByRole('button', { name: '保存' }))
      await waitFor(() => expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ sentFolder: expected })))
      await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    }
    expect(client.listFolders).toHaveBeenCalledWith(account.id)
  })

  it('validates wildcard aliases and up to five distinct Bcc recipients at their fields', async () => {
    const user = userEvent.setup()
    const wildcard = { ...sales, address: '*@example.com', isWildcard: true, bcc: ['a@x', 'B@x'] }
    const client = setup([primary])
    client.saveIdentity.mockResolvedValue([primary, wildcard])
    await user.click(await screen.findByRole('button', { name: '添加别名' }))
    const dialog = within(await screen.findByRole('dialog'))
    const address = dialog.getByLabelText('邮箱地址')
    const bcc = dialog.getByLabelText('自动密送')
    const save = dialog.getByRole('button', { name: '保存' })
    await user.type(address, 'a*b@@example.com')
    expect(dialog.queryByText(/下的任意地址发信/)).not.toBeInTheDocument()
    await user.click(save)
    expect(address).toHaveAttribute('aria-invalid', 'true')
    await user.clear(address)
    await user.type(address, '*@example.com')
    expect(dialog.getByText('可以使用 example.com 下的任意地址发信。')).toBeVisible()
    for (const invalid of ['bad', 'a@x,b@x,c@x,d@x,e@x,f@x']) {
      await user.clear(bcc)
      await user.type(bcc, invalid)
      await user.click(save)
      expect(bcc).toHaveAttribute('aria-invalid', 'true')
      expect(client.saveIdentity).not.toHaveBeenCalled()
    }
    await user.clear(bcc)
    await user.type(bcc, 'a@x, B@x; A@X')
    await user.click(save)
    expect(client.saveIdentity).toHaveBeenCalledWith(expect.objectContaining({ address: '*@example.com', bcc: ['a@x', 'B@x'] }))
    const row = (await screen.findByText('任意地址')).closest('li')!
    expect(row).toHaveTextContent('自动密送 2 个地址')
    expect(within(row).queryByRole('button', { name: '设为默认' })).not.toBeInTheDocument()
  })

  it('prefills suggestions for this account and dismisses them only on request', async () => {
    const user = userEvent.setup()
    const suggestion = { accountId: account.id, address: 'hello@example.com', count: 4, lastSentAt: '2026-12-02T00:00:00Z' }
    const client = setup([primary], [suggestion, { ...suggestion, accountId: 'other', address: 'other@example.com' }])
    client.dismissIdentitySuggestion.mockRejectedValueOnce(new Error()).mockResolvedValueOnce([])
    expect(await screen.findByText('已发送 4 封')).toBeVisible()
    expect(screen.queryByText('other@example.com')).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '添加' }))
    const dialog = within(await screen.findByRole('dialog'))
    expect(dialog.getByLabelText('邮箱地址')).toHaveValue(suggestion.address)
    await user.click(dialog.getByRole('button', { name: '取消' }))
    expect(client.saveIdentity).not.toHaveBeenCalled()
    await user.click(screen.getByRole('button', { name: '忽略' }))
    expect(await screen.findByText('未能忽略这个地址')).toBeVisible()
    expect(screen.getByRole('button', { name: '添加别名' })).toBeEnabled()
    await user.click(screen.getByRole('button', { name: '忽略' }))
    expect(client.dismissIdentitySuggestion).toHaveBeenLastCalledWith(account.id, suggestion.address)
    await waitFor(() => expect(screen.queryByText('你用过这些地址发信')).not.toBeInTheDocument())
  })

  it('keeps the identity list usable when suggestions cannot load', async () => {
    const client = setup([primary, sales], new Error())
    expect(await screen.findByText(sales.address)).toBeVisible()
    expect(client.listIdentitySuggestions).toHaveBeenCalled()
    expect(screen.queryByText('你用过这些地址发信')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '添加别名' })).toBeEnabled()
  })

  it('makes an alias the default and removes one after confirming', async () => {
    const client = setup()
    client.setDefaultIdentity.mockResolvedValue([{ ...primary, isDefault: false }, { ...sales, isDefault: true }])
    client.deleteIdentity.mockResolvedValue([primary])
    const list = await screen.findByRole('list')
    await waitFor(() => expect(within(list).getAllByRole('listitem')).toHaveLength(2))
    const alias = within(list).getAllByRole('listitem')[1]
    await userEvent.click(within(alias).getByRole('button', { name: '设为默认' }))
    expect(client.setDefaultIdentity).toHaveBeenCalledWith({ accountId: account.id, identityId: 'alias-1' })

    await userEvent.click(within(alias).getByRole('button', { name: '删除 sales@example.com' }))
    const confirm = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirm).getByRole('button', { name: '删除' }))
    expect(client.deleteIdentity).toHaveBeenCalledWith('alias-1')
    await waitFor(() => expect(within(list).getAllByRole('listitem')).toHaveLength(1))
  })
})
