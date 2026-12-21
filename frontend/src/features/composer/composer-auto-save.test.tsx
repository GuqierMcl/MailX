import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { ContactDirectoryProvider } from '@/features/contacts/contact-directory'
import type { Contact, Draft } from '@/generated/accounts'
import { Composer } from './composer'

vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly }: { value: string; onChange: (html: string) => void; readOnly?: boolean }) {
      useImperativeHandle(undefined, () => ({}))
      return <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
    },
  }
})

const DRAFT_ID = '6a1f5f34-6c3d-4c6a-9a8a-4b5c6d7e8f90'
const account = exampleAccount({ senderName: '林薇' })

function draft(): Draft {
  return {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
    to: [], cc: [], bcc: [], subject: '', bodyText: '', bodyHtml: '', inReplyTo: null, references: null,
    templateId: null, untouchedFingerprint: null, createdAt: '2026-12-17T00:00:00Z', updatedAt: '2026-12-17T00:00:00Z',
    revision: 1, attachments: [],
  }
}

function savedContact(address: string, displayName = '已保存联系人'): Contact {
  return {
    id: `c-${address}`, bookId: 'local-default', displayName,
    emails: [{ address, label: '', isPrimary: true }],
    company: '', title: '', phone: '', notes: '', isStarred: false, source: 'manual', groupIds: [],
    createdAt: '2026-12-17T00:00:00.000Z', updatedAt: '2026-12-17T00:00:00.000Z',
  }
}

function setup(contacts: Contact[] = []) {
  const client = testClient([account])
  client.listContacts.mockResolvedValue(contacts)
  let current = draft()
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: current.revision + 1 }
    return structuredClone(current)
  })
  render(
    <>
      <Toaster />
      <ContactDirectoryProvider client={client}>
        <Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={vi.fn()} />
      </ContactDirectoryProvider>
    </>,
  )
  return { client }
}

const recipientInput = () => screen.getByRole('combobox', { name: '收件人' })
const hint = () => screen.queryByText('发信后自动将新收件人加入联系人？')

afterEach(() => vi.restoreAllMocks())

describe('composer auto-save contacts hint', () => {
  it('appears non-blockingly for a new recipient and turns the preference on', async () => {
    const { client } = setup()
    await screen.findByRole('combobox', { name: '收件人' })
    expect(hint()).not.toBeInTheDocument()

    await userEvent.type(recipientInput(), 'new.person@example.org{Enter}')
    await waitFor(() => expect(hint()).toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '开启' }))
    await waitFor(() => expect(client.setContactAutoSavePreference).toHaveBeenCalledWith({ autoSaveContacts: true }))
    await waitFor(() => expect(hint()).not.toBeInTheDocument())
    await waitFor(() => expect(screen.getByText('已开启：撤销发送结束后会自动加入联系人')).toBeInTheDocument())
  })

  it('records the dismissal without enabling the preference', async () => {
    const { client } = setup()
    await screen.findByRole('combobox', { name: '收件人' })
    await userEvent.type(recipientInput(), 'another@example.org{Enter}')
    await waitFor(() => expect(hint()).toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '不再提示' }))
    await waitFor(() => expect(client.setContactAutoSavePreference).toHaveBeenCalledWith({ autoSaveContactsPromptDismissed: true }))
    expect(client.setContactAutoSavePreference).not.toHaveBeenCalledWith({ autoSaveContacts: true })
  })

  it('stays hidden for saved contacts, own addresses and no-reply addresses', async () => {
    setup([savedContact('known@example.org')])
    await screen.findByRole('combobox', { name: '收件人' })

    // A new address shows the hint once the directory is loaded, proving the query is ready.
    await userEvent.type(recipientInput(), 'new@example.org{Enter}')
    await waitFor(() => expect(hint()).toBeInTheDocument())
    await userEvent.click(screen.getByRole('button', { name: '移除 new@example.org' }))
    await waitFor(() => expect(hint()).not.toBeInTheDocument())

    await userEvent.type(recipientInput(), 'known@example.org{Enter}')
    await userEvent.type(recipientInput(), 'work@example.com{Enter}')
    await userEvent.type(recipientInput(), 'no-reply@example.org{Enter}')
    await userEvent.type(recipientInput(), 'noreply@example.org{Enter}')
    // Give any pending hint render a chance to appear.
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(hint()).not.toBeInTheDocument()
  })

  it('waits until the contact directory finishes loading before showing the hint', async () => {
    const client = testClient([account])
    let resolveContacts!: (contacts: Contact[]) => void
    client.listContacts.mockImplementation(() => new Promise((resolve) => { resolveContacts = resolve }))
    let current: Draft = { ...draft(), to: [{ name: null, address: 'known.pending@example.org' }] }
    client.getDraft.mockImplementation(async () => structuredClone(current))
    client.updateDraft.mockImplementation(async (request) => {
      current = { ...current, to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, revision: current.revision + 1 }
      return structuredClone(current)
    })

    render(
      <ContactDirectoryProvider client={client}>
        <Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={vi.fn()} />
      </ContactDirectoryProvider>,
    )
    await screen.findByRole('combobox', { name: '收件人' })
    expect(hint()).not.toBeInTheDocument()

    resolveContacts([savedContact('known.pending@example.org')])
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(hint()).not.toBeInTheDocument()
  })
})
