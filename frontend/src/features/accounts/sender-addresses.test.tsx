import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { SenderIdentity } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { exampleAccount, testClient } from './test-fixtures'
import { SenderAddresses } from './sender-addresses'

const account = exampleAccount({ senderName: '林薇' })
const primary: SenderIdentity = {
  id: null, accountId: account.id, address: account.emailAddress, senderName: '林薇', replyTo: null,
  signature: { mode: 'followAccount' }, bcc: [], isWildcard: false, hidden: false, isPrimary: true, isDefault: true,
}
const sales: SenderIdentity = {
  ...primary, id: 'alias-1', address: 'sales@example.com', senderName: null, replyTo: 'team@example.com', isPrimary: false, isDefault: false,
}

function setup(identities: SenderIdentity[] = [primary, sales]) {
  const client = testClient([account])
  client.listIdentities.mockResolvedValue(identities)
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
    // The main address cannot be edited or removed here.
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
      signature: { mode: 'followAccount' }, hidden: true,
    })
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
