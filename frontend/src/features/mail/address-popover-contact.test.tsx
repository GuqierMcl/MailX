import { cleanup, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import { ContactDirectoryProvider } from '@/features/contacts/contact-directory'
import type { Contact } from '@/generated/accounts'
import { AddressChip } from './address-popover'

function savedContact(displayName = '本地 Alice'): Contact {
  return {
    id: 'c-alice', bookId: 'local-default', displayName,
    emails: [{ address: 'alice@example.com', label: '', isPrimary: true }],
    company: '', title: '', phone: '', notes: '', isStarred: false, source: 'manual', groupIds: [],
    createdAt: '2026-12-17T00:00:00.000Z', updatedAt: '2026-12-17T00:00:00.000Z',
  }
}

afterEach(() => vi.restoreAllMocks())

describe('AddressChip contact actions', () => {
  it('saves an unsaved sender as a new contact with an editable name', async () => {
    const client = testClient()
    client.listContacts.mockResolvedValue([])
    client.upsertContact.mockResolvedValue(savedContact('本地 Alice'))
    render(
      <>
        <Toaster />
        <ContactDirectoryProvider client={client}>
          <AddressChip client={client} accountId="acc-1" address={{ name: 'Alice', address: 'alice@example.com' }} />
        </ContactDirectoryProvider>
      </>,
    )
    await userEvent.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    const card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    await userEvent.click(within(card).getByRole('button', { name: '保存为联系人' }))
    const input = within(card).getByLabelText('联系人名称')
    await userEvent.clear(input)
    await userEvent.type(input, '本地 Alice')
    await userEvent.click(within(card).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.upsertContact).toHaveBeenCalledWith(expect.objectContaining({
      displayName: '本地 Alice',
      emails: [{ address: 'alice@example.com', label: '', isPrimary: true }],
    })))
  })

  it('shows the saved name, the original header name and edits the display name in place', async () => {
    const client = testClient()
    client.listContacts.mockResolvedValue([savedContact()])
    client.upsertContact.mockResolvedValue(savedContact('新备注'))
    render(
      <>
        <Toaster />
        <ContactDirectoryProvider client={client}>
          <AddressChip
            client={client}
            accountId="acc-1"
            address={{ name: '本地 Alice', address: 'alice@example.com' }}
            originalName="Alice"
          />
        </ContactDirectoryProvider>
      </>,
    )
    await userEvent.click(await screen.findByRole('button', { name: '本地 Alice <alice@example.com>' }))
    const card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    expect(await within(card).findByText('原名：Alice')).toBeInTheDocument()
    await userEvent.click(await within(card).findByRole('button', { name: '编辑备注名' }))
    const input = within(card).getByLabelText('联系人名称')
    await userEvent.clear(input)
    await userEvent.type(input, '新备注')
    await userEvent.click(within(card).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.upsertContact).toHaveBeenCalledWith(expect.objectContaining({
      id: 'c-alice',
      displayName: '新备注',
    })))
  })

  it('keeps the sender email address visible alongside long display names and shows company, title and notes in the popover', async () => {
    const client = testClient()
    client.listContacts.mockResolvedValue([{
      ...savedContact('Alice Zhang'),
      company: 'Acme Corp',
      title: 'Staff Engineer',
      notes: 'Preferred contact for billing escalations',
    }])
    render(
      <ContactDirectoryProvider client={client}>
        <AddressChip
          client={client}
          accountId="acc-1"
          address={{ name: 'Trusted Billing Team <official@paypal.com> Extra Padding', address: 'spoof@evil.test' }}
          variant="sender"
        />
      </ContactDirectoryProvider>,
    )
    const trigger = screen.getByRole('button', {
      name: 'Trusted Billing Team <official@paypal.com> Extra Padding <spoof@evil.test>',
    })
    expect(trigger.className).toContain('max-w-[calc(100%+0.75rem)]')
    expect(trigger.className).toContain('px-1.5')
    expect(trigger.className).toContain('-mx-1.5')
    const spans = Array.from(trigger.querySelectorAll('span'))
    expect(spans).toHaveLength(2)
    expect(spans[0].className).toContain('min-w-0')
    expect(spans[0].className).not.toContain('shrink-0')
    expect(spans[1].className).toContain('shrink-0')
    expect(spans[1].className).toContain('max-w-[calc(100%-0.375rem)]')
    expect(spans[1]).toHaveTextContent('spoof@evil.test')

    // Also renders company · title and notes in the popover for a saved contact.
    render(
      <ContactDirectoryProvider client={client}>
        <AddressChip
          client={client}
          accountId="acc-1"
          address={{ name: 'Alice Zhang', address: 'alice@example.com' }}
          variant="sender"
        />
      </ContactDirectoryProvider>,
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Alice Zhang <alice@example.com>' }))
    const card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    expect(await within(card).findByText('Acme Corp · Staff Engineer')).toBeInTheDocument()
    expect(within(card).getByText('Preferred contact for billing escalations')).toBeInTheDocument()
  })

  it('opens a context menu on right-click to copy name/address, jump to inline save/edit, or open contact workspace', async () => {
    const client = testClient()
    const writeText = vi.fn().mockResolvedValue(undefined)
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    if (navigator.clipboard) {
      vi.spyOn(navigator.clipboard, 'writeText').mockImplementation(writeText)
    } else {
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    }

    const onOpenContact = vi.fn()
    const onComposeTo = vi.fn()
    const onViewContact = vi.fn()

    try {
      // Unsaved contact: right-click -> copy name & address, then right-click -> Save as contact opens inline form.
      client.listContacts.mockResolvedValue([])
      render(
        <>
          <Toaster />
          <ContactDirectoryProvider client={client}>
            <AddressChip
              client={client}
              accountId="acc-1"
              address={{ name: 'Alice', address: 'alice@example.com' }}
              actions={{ onOpenContact, onComposeTo, onViewContact }}
            />
          </ContactDirectoryProvider>
        </>,
      )

      const trigger = await screen.findByRole('button', { name: 'Alice <alice@example.com>' })
      fireEvent.contextMenu(trigger, { clientX: 20, clientY: 20 })
      const menu = await screen.findByRole('menu', { name: 'alice@example.com 地址菜单' })
      await userEvent.click(within(menu).getByRole('menuitem', { name: '复制姓名与地址' }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('Alice <alice@example.com>'))

      fireEvent.contextMenu(trigger, { clientX: 20, clientY: 20 })
      const saveMenu = await screen.findByRole('menu', { name: 'alice@example.com 地址菜单' })
      await userEvent.click(within(saveMenu).getByRole('menuitem', { name: '保存为联系人' }))
      const card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
      expect(within(card).getByLabelText('联系人名称')).toHaveValue('Alice')
      await userEvent.click(within(card).getByRole('button', { name: '取消' }))

      // Left-click popover also exposes Copy name and address, and closing via an action clears stale initialEdit.
      await userEvent.click(within(card).getByRole('button', { name: '复制姓名与地址' }))
      await waitFor(() => expect(writeText).toHaveBeenLastCalledWith('Alice <alice@example.com>'))
      await userEvent.click(within(card).getByRole('button', { name: '撰写邮件' }))
      expect(onComposeTo).toHaveBeenCalledTimes(1)
      await userEvent.click(trigger)
      const reopenedCard = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
      expect(within(reopenedCard).queryByLabelText('联系人名称')).not.toBeInTheDocument()
      await userEvent.keyboard('{Escape}')

      // Saved contact: right-click offers Edit full details -> calls onOpenContact(id, true).
      cleanup()
      client.listContacts.mockResolvedValue([savedContact('本地 Alice')])
      render(
        <>
          <Toaster />
          <ContactDirectoryProvider client={client}>
            <AddressChip
              client={client}
              accountId="acc-1"
              address={{ name: '本地 Alice', address: 'alice@example.com' }}
              originalName="Alice"
              actions={{ onOpenContact, onComposeTo, onViewContact }}
            />
          </ContactDirectoryProvider>
        </>,
      )
      const savedTrigger = await screen.findByRole('button', { name: '本地 Alice <alice@example.com>' })
      await waitFor(() => expect(client.listContacts).toHaveBeenCalledTimes(2))
      fireEvent.contextMenu(savedTrigger, { clientX: 20, clientY: 20 })
      const savedMenu = await screen.findByRole('menu', { name: 'alice@example.com 地址菜单' })
      await userEvent.click(await within(savedMenu).findByRole('menuitem', { name: '编辑完整资料' }))
      expect(onOpenContact).toHaveBeenCalledWith('c-alice', true)
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
    }
  })
})
