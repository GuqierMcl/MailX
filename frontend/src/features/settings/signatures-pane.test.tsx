import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { render, screen, waitFor } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { SenderIdentity, Signature, SignaturesState } from '@/generated/accounts'
import { resolveEffectiveSignatureId } from './signature-defaults'
import { SignaturesSection } from './signatures-pane'

const sig = (id: string, name: string, isDefault = false): Signature => ({
  id,
  name,
  bodyHtml: `<p>${name}</p>`,
  bodyText: name,
  editorMode: 'visual',
  images: [],
  isDefault,
  createdAt: '2026-12-24T00:00:00Z',
  updatedAt: '2026-12-24T00:00:00Z',
})

describe('resolveEffectiveSignatureId', () => {
  const full = sig('sig-full', '完整签名', true)
  const short = sig('sig-short', '简短回复', false)
  const work = sig('sig-work', '工作签名', false)

  it('resolves global, account Auto inheritance, and alias overrides identically to Core', () => {
    const state: SignaturesState = {
      signatures: [full, short, work],
      accountDefaults: [{ accountId: 'acc-work', selection: { mode: 'specific', signatureId: work.id } }],
      replyDefault: { mode: 'specific', signatureId: short.id },
      accountReplyDefaults: [],
    }
    // Account without new-mail override uses global new & global reply.
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'new')).toBe(full.id)
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'reply')).toBe(short.id)
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'replyAll')).toBe(short.id)
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'forward')).toBe(short.id)

    // Account with new-mail override and Auto reply inherits its own new-mail signature (no cross-account leak).
    expect(resolveEffectiveSignatureId(state, 'acc-work', 'new')).toBe(work.id)
    expect(resolveEffectiveSignatureId(state, 'acc-work', 'reply')).toBe(work.id)

    // Explicit FollowGlobal lets acc-work opt into global reply signature.
    const optIn: SignaturesState = {
      ...state,
      accountReplyDefaults: [{ accountId: 'acc-work', selection: { mode: 'followGlobal' } }],
    }
    expect(resolveEffectiveSignatureId(optIn, 'acc-work', 'reply')).toBe(short.id)

    // Alias with specific new + explicit None reply suppresses reply only.
    const alias: SenderIdentity = {
      id: 'alias-1',
      accountId: 'acc-default',
      address: 'sales@example.com',
      senderName: null,
      replyTo: null,
      bcc: [],
      isWildcard: false,
      signature: { mode: 'specific', signatureId: work.id },
      replySignature: { mode: 'none' },
      template: [],
      hidden: false,
      isPrimary: false,
      isDefault: false,
      smtp: null,
      sentFolder: null,
    }
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'new', alias)).toBe(work.id)
    expect(resolveEffectiveSignatureId(state, 'acc-default', 'reply', alias)).toBeNull()
  })
})

describe('SignaturesSection reply defaults', () => {
  it('sets global and per-account reply/forward default signatures and warns when deleting an in-use reply default', async () => {
    const account = exampleAccount({ displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const full = sig('sig-full', '完整签名', true)
    const short = sig('sig-short', '简短回复', false)
    let state: SignaturesState = {
      signatures: [full, short],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    }
    const client = testClient([account])
    client.listSignatures.mockImplementation(async () => structuredClone(state))
    client.setDefaultSignature.mockImplementation(async (request) => {
      if (request.replySelection) {
        state = { ...state, replyDefault: request.replySelection }
      } else {
        state = {
          ...state,
          signatures: state.signatures.map((item) => ({ ...item, isDefault: item.id === request.signatureId })),
        }
      }
      return structuredClone(state)
    })
    client.setAccountDefaultSignature.mockImplementation(async (request) => {
      if (request.replySelection) {
        state = {
          ...state,
          accountReplyDefaults: request.replySelection.mode === 'auto'
            ? []
            : [{ accountId: request.accountId, selection: request.replySelection }],
        }
      }
      return structuredClone(state)
    })

    render(<SignaturesSection client={client} />)
    await screen.findByText('全局默认签名')

    // Explicitly choosing the same signature as global new default keeps the combined "默认签名" badge.
    await userEvent.click(document.getElementById('signature.global.reply')!)
    await userEvent.click(await screen.findByRole('option', { name: '完整签名' }))
    await waitFor(() => expect(screen.getByText('默认签名')).toBeInTheDocument())
    expect(screen.queryByText('新邮件默认')).not.toBeInTheDocument()

    // Pick a distinct global reply/forward signature.
    await userEvent.click(document.getElementById('signature.global.reply')!)
    await userEvent.click(await screen.findByRole('option', { name: '简短回复' }))
    await waitFor(() => expect(client.setDefaultSignature).toHaveBeenCalledWith({
      signatureId: null,
      replySelection: { mode: 'specific', signatureId: short.id },
    }))
    expect(await screen.findByText('新邮件默认')).toBeInTheDocument()
    expect(await screen.findByText('回复默认')).toBeInTheDocument()

    // Pick per-account reply/forward override = None.
    await userEvent.click(document.getElementById(`signature.replyDefault.${account.id}`)!)
    await userEvent.click(await screen.findByRole('option', { name: '无' }))
    await waitFor(() => expect(client.setAccountDefaultSignature).toHaveBeenCalledWith({
      accountId: account.id,
      replySelection: { mode: 'none' },
    }))

    // Deleting the reply-default signature shows the in-use warning.
    await userEvent.click(screen.getByRole('button', { name: '删除 简短回复' }))
    expect(await screen.findByText('已设为默认的账号将改为不使用签名，已保存的草稿不受影响。')).toBeInTheDocument()
  })
})
