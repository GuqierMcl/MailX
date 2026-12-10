import { render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { Account } from '@/generated/accounts'
import { exampleAccount, examplePop3Account } from '@/features/accounts/test-fixtures'
import { SenderPicker } from './sender-picker'

/** The outgoing server a POP3 account may have; without it the account can only receive. */
function pop3WithSmtp(): Account {
  const base = examplePop3Account({ id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', displayName: 'POP3 发信', emailAddress: 'send@pop3.example.com' })
  if (base.authentication.kind !== 'pop3') throw new Error('expected a POP3 authentication summary')
  return {
    ...base,
    smtp: { host: 'smtp.pop3.example.com', port: 465, tls: 'implicit', username: 'me' },
    // The outgoing credential sits beside the receiving one, not inside it.
    authentication: {
      kind: 'pop3',
      pop3: base.authentication.pop3,
      smtp: { id: 'auth-s', generation: 1, credentialConfigured: true, trust: 'trusted' },
    },
  } as Account
}

function picker(accounts: Account[], value: { accountId: string; senderAddress: string | null }) {
  return (
    <>
      <span id="from-label">发件人</span>
      <SenderPicker
        accounts={accounts}
        identities={undefined}
        value={value}
        current={undefined}
        wildcard={undefined}
        onWildcardChange={vi.fn()}
        labelId="from-label"
        onChange={vi.fn()}
      />
    </>
  )
}

describe('sender list capabilities', () => {
  it('leaves out a receive-only POP3 account from the choice', async () => {
    const work = exampleAccount({ displayName: '工作邮箱' })
    const receiveOnly = examplePop3Account({ displayName: '只收信' })
    const sending = pop3WithSmtp()
    render(picker([work, receiveOnly, sending], { accountId: work.id, senderAddress: null }))

    await userEvent.click(screen.getByLabelText('发件人'))
    expect(await screen.findByRole('option', { name: /工作邮箱/ })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: /POP3 发信/ })).toBeInTheDocument()
    expect(screen.queryByRole('option', { name: /只收信/ })).not.toBeInTheDocument()
  })

  it('does not offer a choice at all when only a receive-only account is left out', () => {
    // One sendable account and one that can never send: nothing to choose between.
    const work = exampleAccount()
    const receiveOnly = examplePop3Account()
    render(picker([work, receiveOnly], { accountId: work.id, senderAddress: null }))
    expect(screen.queryByRole('combobox', { name: '发件人' })).not.toBeInTheDocument()
    expect(screen.getByRole('group', { name: /工作邮箱/ })).toBeInTheDocument()
  })
})
