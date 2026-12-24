import { describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { ComposePane } from './compose-pane'

describe('compose account choices', () => {
  it('uses display order for choices while retaining the saved default sender', async () => {
    const first = exampleAccount()
    const second = exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人', emailAddress: 'home@example.com' })
    const client = testClient([first, second])
    await client.updateSettings({ compose: { defaultAccountId: first.id, undoSendSeconds: 0, openMode: 'window' }, layout: { accountOrder: [second.id, first.id] } })
    client.updateSettings.mockClear()
    render(<ComposePane client={client} />)
    const sender = await screen.findByRole('combobox', { name: '默认发件账号' })
    expect(sender).toHaveTextContent(first.emailAddress)
    await userEvent.click(sender)
    const options = await screen.findAllByRole('option')
    expect(options).toHaveLength(3)
    expect(options[1]).toHaveTextContent(second.emailAddress)
    expect(options[2]).toHaveTextContent(first.emailAddress)
    expect(client.updateSettings).not.toHaveBeenCalled()
  })

  it('lets the sender and recipient rows stay expanded while writing', async () => {
    const client = testClient([exampleAccount()])
    render(<ComposePane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '编辑正文时收起发件人与收件人' })
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({ compose: expect.objectContaining({ collapseHeader: false }) }))
    expect(toggle).not.toBeChecked()
  })

  it('keeps the server draft mirror off by default and saves turning it on', async () => {
    const client = testClient([exampleAccount()])
    render(<ComposePane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '在服务器草稿箱保留草稿副本' })
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({ mail: expect.objectContaining({ mirrorDraftsToServer: true }) }))
    expect(toggle).toBeChecked()
  })

  it('offers where the composer opens and saves the choice', async () => {
    const client = testClient([exampleAccount()])
    render(<ComposePane client={client} />)
    const mode = await screen.findByRole('radiogroup', { name: '写信打开方式' })
    expect(within(mode).getAllByRole('radio').map((option) => option.textContent)).toEqual(['新窗口', '悬浮小窗', '阅读区内'])
    expect(within(mode).getByRole('radio', { name: '新窗口' })).toBeChecked()
    await userEvent.click(within(mode).getByRole('radio', { name: '悬浮小窗' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({ compose: expect.objectContaining({ openMode: 'floating' }) }))
    expect(within(mode).getByRole('radio', { name: '悬浮小窗' })).toBeChecked()
    await userEvent.click(within(mode).getByRole('radio', { name: '阅读区内' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({ compose: expect.objectContaining({ openMode: 'inline' }) }))
    expect(within(mode).getByRole('radio', { name: '阅读区内' })).toBeChecked()
  })
})
