import { fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { MailProfileDialog } from './mail-profile-dialog'
import { exampleAccount, examplePop3Account } from './test-fixtures'

const platform = vi.hoisted(() => ({ isMac: true }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  get isMac() { return platform.isMac },
}))

const company = exampleAccount({ displayName: 'Company' })
const ops = exampleAccount({
  id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
  displayName: 'Operations',
  emailAddress: 'ops@example.com',
})
const personal = examplePop3Account({ displayName: 'Personal' })
const profile = {
  id: 'dddddddd-dddd-4ddd-8ddd-dddddddddddd',
  name: 'Work',
  color: '#2563eb',
  accountIds: [company.id, ops.id],
  defaultSenderAccountId: ops.id,
}

describe('MailProfileDialog', () => {
  beforeEach(() => { platform.isMac = true })

  it('saves selected accounts and an eligible sender, trimming the name', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined)
    const onClose = vi.fn()
    render(<MailProfileDialog profile={null} profiles={[]} accounts={[company, ops, personal]} onSave={onSave} onClose={onClose} />)
    const create = screen.getByRole('button', { name: '创建' })
    fireEvent.change(screen.getByRole('textbox', { name: '名称' }), { target: { value: ' Work ' } })
    expect(create).toBeDisabled()
    for (const name of ['Company', 'Operations', 'Personal']) {
      fireEvent.click(screen.getByRole('checkbox', { name: new RegExp(name) }))
    }
    const sender = screen.getByRole('combobox', { name: '默认发件账号' })
    await userEvent.click(sender)
    expect(screen.queryByRole('option', { name: /Personal/ })).not.toBeInTheDocument()
    await userEvent.click(await screen.findByRole('option', { name: /Operations/ }))
    fireEvent.click(create)
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce())
    expect(onSave).toHaveBeenCalledExactlyOnceWith({
      id: expect.any(String), name: 'Work', color: '#2563eb', accountIds: [company.id, ops.id, personal.id], defaultSenderAccountId: ops.id,
    })
  })

  it.each([
    { choice: 1, isMac: false, prefix: 'Ctrl+', expectedSlots: ['new', 'taken'] },
    { choice: 0, isMac: true, prefix: '⌘', expectedSlots: [null, 'taken'] },
    { choice: 3, isMac: false, prefix: 'Ctrl+', expectedSlots: undefined },
  ])('shows the next automatic number and can create with shortcut choice $choice', async ({ choice, isMac, prefix, expectedSlots }) => {
    platform.isMac = isMac
    const taken = { ...profile, id: 'taken' }
    const onSave = vi.fn<React.ComponentProps<typeof MailProfileDialog>['onSave']>().mockResolvedValue(undefined)
    render(<MailProfileDialog profile={null} profiles={[taken]} shortcutSlots={[null, taken.id]}
      accounts={[company]} onSave={onSave} onClose={vi.fn()} />)
    const shortcut = screen.getByRole('combobox', { name: '键盘快捷键' })
    expect(shortcut).toHaveTextContent(`${prefix}3`)
    fireEvent.change(screen.getByRole('textbox', { name: '名称' }), { target: { value: 'Company' } })
    fireEvent.click(screen.getByRole('checkbox', { name: /Company/ }))
    await userEvent.click(shortcut)
    expect(await screen.findByRole('option', { name: `${prefix}3`, selected: true })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: `${prefix}2 · Work` })).toHaveAttribute('aria-disabled', 'true')
    await userEvent.click(screen.getByRole('option', { name: choice ? `${prefix}${choice}` : '无' }))
    fireEvent.click(screen.getByRole('button', { name: '创建' }))
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce())
    const [created, slots] = onSave.mock.calls[0]
    expect(created.accountIds).toEqual([company.id])
    expect(created.id).toMatch(/^[\da-f-]{36}$/)
    expect(slots).toEqual(expectedSlots?.map((slot) => slot === 'new' ? created.id : slot))
  })

  it('keeps the editor open after a failed save and clears a removed sender', async () => {
    const onSave = vi.fn().mockRejectedValue(new Error('disk full'))
    const onClose = vi.fn()
    render(<MailProfileDialog profile={profile} profiles={[profile]} accounts={[company, ops]} onSave={onSave} onClose={onClose} />)
    fireEvent.click(screen.getByRole('checkbox', { name: /Operations/ }))
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('无法保存邮箱分组')
    expect(onSave).toHaveBeenCalledExactlyOnceWith({
      id: profile.id, name: 'Work', color: profile.color, accountIds: [company.id], defaultSenderAccountId: null,
    })
    expect(screen.getByRole('textbox', { name: '名称' })).toHaveValue('Work')
    expect(onClose).not.toHaveBeenCalled()
  })

  it('renames a profile whose saved mailbox and sender no longer exist', async () => {
    const staleProfile = { ...profile, accountIds: [ops.id] }
    const onSave = vi.fn().mockResolvedValue(undefined)
    render(<MailProfileDialog profile={staleProfile} profiles={[staleProfile]} accounts={[company]} onSave={onSave} onClose={vi.fn()} />)
    fireEvent.change(screen.getByRole('textbox', { name: '名称' }), { target: { value: 'Renamed Work' } })
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(onSave).toHaveBeenCalledExactlyOnceWith({
      ...staleProfile, name: 'Renamed Work', accountIds: [], defaultSenderAccountId: null,
    })
  })

  it.each([
    { choice: 1, isMac: true, prefix: '⌘', slots: undefined },
    { choice: 0, isMac: false, prefix: 'Ctrl+', slots: [null, 'home'] },
    { choice: 6, isMac: true, prefix: '⌘', slots: [null, 'home', null, null, null, profile.id] },
  ])('submits a rename with shortcut choice $choice and leaves the other profile in slot 2', async ({ choice, isMac, prefix, slots }) => {
    platform.isMac = isMac
    const home = { ...profile, id: 'home', name: 'Home' }
    const onSave = vi.fn().mockResolvedValue(undefined)
    render(<MailProfileDialog profile={profile} profiles={[home, profile]} shortcutSlots={[profile.id, home.id]}
      accounts={[company, ops]} onSave={onSave} onClose={vi.fn()} />)
    const shortcut = screen.getByRole('combobox', { name: '键盘快捷键' })
    fireEvent.change(screen.getByRole('textbox', { name: '名称' }), { target: { value: 'New Work' } })
    await userEvent.click(shortcut)
    expect(await screen.findByRole('option', { name: `${prefix}1`, selected: true })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: `${prefix}2 · Home` })).toHaveAttribute('aria-disabled', 'true')
    await userEvent.click(screen.getByRole('option', { name: choice ? `${prefix}${choice}` : '无' }))
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    const renamed = { ...profile, name: 'New Work' }
    await waitFor(() => expect(onSave).toHaveBeenCalledExactlyOnceWith(renamed, ...(slots ? [slots] : [])))
  })

  it('asks before deleting a profile and confirms that mail is kept', async () => {
    const onDelete = vi.fn().mockResolvedValue(undefined)
    const onClose = vi.fn()
    render(<MailProfileDialog profile={profile} profiles={[profile]} accounts={[company, ops]} onSave={vi.fn()} onDelete={onDelete} onClose={onClose} />)
    fireEvent.click(screen.getByRole('button', { name: '删除邮箱分组' }))
    expect(screen.getByText('邮箱账号和邮件都会保留。')).toBeInTheDocument()
    expect(onDelete).not.toHaveBeenCalled()
    expect(screen.getByRole('button', { name: '取消' })).toHaveFocus()
    fireEvent.click(screen.getByRole('button', { name: '删除邮箱分组' }))
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce())
    expect(onDelete).toHaveBeenCalledExactlyOnceWith(profile.id)
  })
})
