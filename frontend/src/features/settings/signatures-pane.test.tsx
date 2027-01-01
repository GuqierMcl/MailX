import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen, waitFor, within } from '@/test/render'
import { exampleAccount, examplePop3Account, testClient } from '@/features/accounts/test-fixtures'
import type { SenderIdentity, Signature, SignaturesState } from '@/generated/accounts'
import { resolveEffectiveSignatureId } from './signature-defaults'
import { SignaturesSection } from './signatures-pane'

afterEach(() => {
  vi.doUnmock('./signature-dialog')
  vi.restoreAllMocks()
})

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

  it('toggles the default signature divider setting and renders account selects full-width in a 2-column grid', async () => {
    const account = exampleAccount({
      displayName: '很长很长的工作邮箱名称',
      emailAddress: 'very-long-account-address@subdomain.example.com',
    })
    const full = sig('sig-full', '完整签名', true)
    const client = testClient([account])
    client.listSignatures.mockResolvedValue({
      signatures: [full],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })

    render(<SignaturesSection client={client} />)
    const dividerSwitch = await screen.findByRole('switch', { name: '签名上方添加分隔线' })
    expect(dividerSwitch).toBeChecked()

    const newSelect = document.getElementById(`signature.default.${account.id}`)!
    const replySelect = document.getElementById(`signature.replyDefault.${account.id}`)!
    expect(newSelect.className).toContain('w-full')
    expect(replySelect.className).toContain('w-full')
    const grid = newSelect.parentElement?.parentElement
    expect(grid?.className).toContain('grid-cols-1')
    expect(grid?.className).toContain('@sm/field-group:grid-cols-2')

    await userEvent.click(dividerSwitch)
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({
      compose: expect.objectContaining({ signatureDivider: false }),
    }))
  })

  it('excludes non-sendable accounts (local folders and receive-only POP3) from per-account defaults', async () => {
    const sendable = exampleAccount({ displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const localOnly = {
      ...exampleAccount({ id: 'local', displayName: 'Local Folders', emailAddress: '' }),
      authentication: { kind: 'local' as const },
    }
    const receiveOnly = examplePop3Account({
      id: 'pop-only',
      displayName: '纯收信 POP3',
      emailAddress: 'pop@example.com',
      smtp: undefined,
    })
    const client = testClient([sendable, localOnly, receiveOnly])
    client.listSignatures.mockResolvedValue({
      signatures: [sig('sig-full', '完整签名', true)],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })

    render(<SignaturesSection client={client} />)
    await screen.findByText('工作邮箱')
    expect(screen.queryByText('Local Folders')).not.toBeInTheDocument()
    expect(screen.queryByText('纯收信 POP3')).not.toBeInTheDocument()
  })

  it('lazy-loads SignatureDialog when clicking Add signature', async () => {
    const client = testClient([exampleAccount()])
    client.listSignatures.mockResolvedValue({
      signatures: [],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })

    render(<SignaturesSection client={client} />)
    await userEvent.click(await screen.findByRole('button', { name: '新建签名' }))
    const dialog = await screen.findByRole('dialog', { name: '新建签名' })
    expect(within(dialog).getByRole('textbox', { name: '名称' })).toBeInTheDocument()
  })

  it('isolates a SignatureDialog chunk load failure inside SignaturesSection and retries on recovery', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    vi.resetModules()
    vi.doMock('./signature-dialog', () => {
      throw new Error('Signature editor chunk unavailable')
    })
    const { SettingsDialog } = await import('./settings-dialog')

    const client = testClient([exampleAccount()])
    client.listSignatures.mockResolvedValue({
      signatures: [sig('sig-full', '完整签名', true)],
      accountDefaults: [],
      replyDefault: { mode: 'followNew' },
      accountReplyDefaults: [],
    })

    render(<SettingsDialog client={client} target={{ section: 'compose' }} onClose={vi.fn()} />)
    const settingsDialog = screen.getByRole('dialog', { name: '设置' })
    expect(await within(settingsDialog).findByRole('button', { name: '编辑 完整签名' })).toBeInTheDocument()

    await userEvent.click(within(settingsDialog).getByRole('button', { name: '新建签名' }))

    expect(await within(settingsDialog).findByRole('alert')).toHaveTextContent('编辑器加载失败')
    expect(client.reportUiFailure).toHaveBeenCalledWith('app')
    expect(within(settingsDialog).getByRole('button', { name: '编辑 完整签名' })).toBeInTheDocument()
    expect(within(settingsDialog).queryByText('无法显示此设置页')).not.toBeInTheDocument()
    expect(screen.queryByRole('dialog', { name: '新建签名' })).not.toBeInTheDocument()

    vi.doUnmock('./signature-dialog')
    await userEvent.click(within(settingsDialog).getByRole('button', { name: '新建签名' }))

    const editorDialog = await screen.findByRole('dialog', { name: '新建签名' })
    expect(within(editorDialog).getByRole('textbox', { name: '名称' })).toBeInTheDocument()
    expect(within(settingsDialog).queryByText('编辑器加载失败')).not.toBeInTheDocument()
  })
})
