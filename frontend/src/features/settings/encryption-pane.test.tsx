import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { OpenPgpImportPreview, OpenPgpKeyInfo, OpenPgpState } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { EncryptionPane } from './encryption-pane'
import { formatFingerprint, readKeyFile } from './openpgp-queries'

vi.mock('@/components/ui/toast', () => ({ toast: { success: vi.fn(), info: vi.fn(), error: vi.fn(), close: vi.fn() } }))

const clipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  vi.clearAllMocks()
  if (clipboard) Object.defineProperty(navigator, 'clipboard', clipboard)
  else Reflect.deleteProperty(navigator, 'clipboard')
})

const FINGERPRINT = '018DD354939111B4580660804E3A522ECB5816EE'

function key(overrides: Partial<OpenPgpKeyInfo> = {}): OpenPgpKeyInfo {
  return {
    fingerprint: FINGERPRINT,
    keyId: FINGERPRINT.slice(24),
    version: 4,
    algorithm: 'RSA 3072',
    createdAt: '2026-12-08T00:00:00Z',
    expiresAt: '2028-12-07T00:00:00Z',
    status: 'valid',
    userIds: [{ value: 'Lin Chen <lin@example.com>', name: 'Lin Chen', email: 'lin@example.com', primary: true, revoked: false }],
    subkeys: [{
      fingerprint: 'B'.repeat(40), keyId: 'B'.repeat(16), algorithm: 'RSA 3072', createdAt: '2026-12-08T00:00:00Z',
      expiresAt: null, status: 'valid', canEncrypt: true, canSign: false, canAuthenticate: false,
    }],
    canEncrypt: true,
    canSign: true,
    hasSecret: false,
    importedAt: '2026-12-08T00:00:00Z',
    ...overrides,
  }
}

function setup(state: Partial<OpenPgpState> = {}) {
  const client = testClient([exampleAccount()])
  const initial: OpenPgpState = { keys: [], ownAddresses: ['lin@example.com'], senderKeys: [], ...state }
  client.openPgpState.mockResolvedValue(initial)
  render(<EncryptionPane client={client} />)
  return { client, initial }
}

async function expandKeyManager() {
  await userEvent.click(await screen.findByRole('button', { name: /OpenPGP 密钥管理/ }))
}

/** One of the user's own keys: with a secret key, no subkeys. */
function ownKey(overrides: Partial<OpenPgpKeyInfo> = {}): OpenPgpKeyInfo {
  return key({ algorithm: 'EdDSA Ed25519', expiresAt: '2029-12-07T00:00:00Z', subkeys: [], hasSecret: true, ...overrides })
}

async function openKey() {
  await userEvent.click(await screen.findByRole('button', { name: /Lin Chen/ }))
}

const lockedPreview: OpenPgpImportPreview = {
  candidates: [{ key: key({ hasSecret: true, importedAt: null }), secretLocked: true, existing: 'none' }],
  skipped: 1,
}

describe('OpenPGP key manager', () => {
  it('keeps the OpenPGP key manager collapsed until opened', async () => {
    setup()
    const trigger = await screen.findByRole('button', { name: /OpenPGP 密钥管理/ })
    expect(trigger).toHaveAttribute('aria-expanded', 'false')
    expect(screen.queryByRole('button', { name: '导入密钥…' })).not.toBeInTheDocument()
    await userEvent.click(trigger)
    expect(trigger).toHaveAttribute('aria-expanded', 'true')
    expect(screen.getByRole('button', { name: '导入密钥…' })).toBeInTheDocument()
  })

  it('places the S/MIME certificate section after OpenPGP key management', async () => {
    setup()
    const openpgp = await screen.findByText('OpenPGP 密钥管理')
    const smime = await screen.findByText('S/MIME 证书管理')
    expect(openpgp.compareDocumentPosition(smime) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('starts empty with a row per own address', async () => {
    setup()
    await expandKeyManager()
    expect(await screen.findByText('还没有密钥。')).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: 'lin@example.com' })).toHaveTextContent('无')
  })

  it('previews pasted keys and imports them with the secret key password', async () => {
    const { client, initial } = setup()
    client.previewOpenPgpImport.mockResolvedValue(lockedPreview)
    client.importOpenPgpKeys.mockResolvedValue({
      outcomes: [{ fingerprint: FINGERPRINT, change: 'added', secretAdded: true }],
      state: { ...initial, keys: [key({ hasSecret: true })] },
    })

    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    const continueButton = within(dialog).getByRole('button', { name: '继续' })
    expect(continueButton).toBeDisabled()
    await userEvent.type(within(dialog).getByRole('textbox', { name: '密钥文本' }), '-----BEGIN PGP PRIVATE KEY BLOCK-----')
    await userEvent.click(continueButton)
    expect(client.previewOpenPgpImport).toHaveBeenCalledWith({ kind: 'armored', text: '-----BEGIN PGP PRIVATE KEY BLOCK-----' })

    expect(await within(dialog).findByText('Lin Chen <lin@example.com>')).toBeInTheDocument()
    expect(within(dialog).getByText(formatFingerprint(FINGERPRINT))).toBeInTheDocument()
    expect(within(dialog).getByText('其中有 1 个密钥无法使用，已略过。')).toBeInTheDocument()
    const importButton = within(dialog).getByRole('button', { name: '导入 1 个密钥' })
    expect(importButton).toBeDisabled()
    await userEvent.type(within(dialog).getByLabelText('私钥密码'), 'secret words')
    await userEvent.click(importButton)

    await waitFor(() => expect(client.importOpenPgpKeys).toHaveBeenCalledWith({
      source: { kind: 'armored', text: '-----BEGIN PGP PRIVATE KEY BLOCK-----' },
      fingerprints: [FINGERPRINT],
      passphrase: 'secret words',
    }))
    expect(toast.success).toHaveBeenCalledWith('已导入 1 个密钥')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(await screen.findByText('1 个密钥')).toBeInTheDocument()
  })

  it('keeps the dialog open and explains a wrong password', async () => {
    const { client } = setup()
    client.previewOpenPgpImport.mockResolvedValue(lockedPreview)
    client.importOpenPgpKeys.mockRejectedValue(new MailxClientError({ code: 'openPgpWrongPassphrase', message: '密码不正确，无法解锁私钥。', field: null }))

    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '密钥文本' }), 'x')
    await userEvent.click(within(dialog).getByRole('button', { name: '继续' }))
    await userEvent.type(await within(dialog).findByLabelText('私钥密码'), 'guess')
    await userEvent.click(within(dialog).getByRole('button', { name: '导入 1 个密钥' }))

    const alert = await within(dialog).findByRole('alert')
    expect(alert).toHaveTextContent('无法导入密钥')
    expect(alert).toHaveTextContent('密码不正确，无法解锁私钥。')
    expect(toast.success).not.toHaveBeenCalled()
  })

  it('shows why pasted text holds no keys', async () => {
    const { client } = setup()
    client.previewOpenPgpImport.mockRejectedValue(new MailxClientError({ code: 'openPgpNoKeys', message: '没有找到可用的 OpenPGP 密钥。', field: null }))
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '密钥文本' }), 'hello')
    await userEvent.click(within(dialog).getByRole('button', { name: '继续' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('没有找到可用的 OpenPGP 密钥。')
  })

  it('reads a picked key file as base64', async () => {
    const { client } = setup()
    client.previewOpenPgpImport.mockResolvedValue({ candidates: [{ key: key({ importedAt: null }), secretLocked: false, existing: 'none' }], skipped: 0 })
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    const bytes = new Uint8Array([0x99, 0x01, 0x8d, 0x04, 0xff])
    await userEvent.upload(within(dialog).getByTestId('openpgp-key-file'), new File([bytes], 'lin.gpg'))
    await waitFor(() => expect(client.previewOpenPgpImport).toHaveBeenCalledWith({ kind: 'file', base64: 'mQGNBP8=' }))
    // A public key needs no password.
    expect(await within(dialog).findByRole('button', { name: '导入 1 个密钥' })).toBeEnabled()
    expect(within(dialog).queryByLabelText('私钥密码')).not.toBeInTheDocument()
  })

  it('copies a public key to share it', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    const { client } = setup({ keys: [key()] })
    client.exportOpenPgpPublicKey.mockResolvedValue('-----BEGIN PGP PUBLIC KEY BLOCK-----')
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '复制公钥' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('-----BEGIN PGP PUBLIC KEY BLOCK-----'))
    expect(client.exportOpenPgpPublicKey).toHaveBeenCalledWith(FINGERPRINT)
    expect(toast.success).toHaveBeenCalledWith('已复制公钥')
  })

  it('shows key details when a key is expanded', async () => {
    setup({ keys: [key()] })
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: /Lin Chen/ }))
    const fingerprint = await screen.findByText(formatFingerprint(FINGERPRINT))
    expect(fingerprint).toBeInTheDocument()
    expect(fingerprint).toHaveClass('select-all')
    const details = fingerprint.closest('dl')
    expect(details).toHaveClass('select-text', '[&_dt]:select-none')
    expect(details).not.toHaveClass('[&_dd]:select-text')
    expect(screen.getAllByText('RSA 3072').length).toBeGreaterThan(0)
    expect(screen.getByText('签名 · 加密')).toBeInTheDocument()
  })

  it('asks before deleting a secret key and confirms it explicitly', async () => {
    const secret = key({ hasSecret: true })
    const { client, initial } = setup({ keys: [secret], senderKeys: [{ address: 'lin@example.com', fingerprint: FINGERPRINT, encryptByDefault: false, signByDefault: false }] })
    client.deleteOpenPgpKey.mockResolvedValue(initial)
    await expandKeyManager()
    expect(await screen.findByText('私钥')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const alert = await screen.findByRole('alertdialog', { name: '删除这个密钥及其私钥？' })
    expect(alert).toHaveTextContent('如果没有私钥备份，将无法再阅读用它加密的邮件。')
    await userEvent.click(within(alert).getByRole('button', { name: '删除密钥和私钥' }))
    await waitFor(() => expect(client.deleteOpenPgpKey).toHaveBeenCalledWith({ fingerprint: FINGERPRINT, confirmSecret: true }))
  })

  it('chooses the personal key of an address', async () => {
    const secret = key({ hasSecret: true })
    const publicOnly = key({ fingerprint: 'C'.repeat(40), keyId: 'C'.repeat(16), userIds: [{ value: 'Bob <bob@example.com>', name: 'Bob', email: 'bob@example.com', primary: true, revoked: false }] })
    const { client, initial } = setup({ keys: [secret, publicOnly] })
    client.setOpenPgpSenderKey.mockResolvedValue({ ...initial, keys: [secret, publicOnly], senderKeys: [{ address: 'lin@example.com', fingerprint: FINGERPRINT, encryptByDefault: false, signByDefault: false }] })
    await userEvent.click(await screen.findByRole('combobox', { name: 'lin@example.com' }))
    // Only keys with a secret key are offered.
    expect(screen.queryByRole('option', { name: /Bob/ })).not.toBeInTheDocument()
    await userEvent.click(await screen.findByRole('option', { name: /Lin Chen/ }))
    await waitFor(() => expect(client.setOpenPgpSenderKey).toHaveBeenCalledWith({ address: 'lin@example.com', fingerprint: FINGERPRINT }))
  })
})

describe('key file reading', () => {
  it('base64-encodes bytes across chunk boundaries', async () => {
    const bytes = new Uint8Array(0x8000 * 2 + 3).map((_, index) => index % 251)
    const encoded = await readKeyFile(new Blob([bytes]))
    expect(Uint8Array.from(atob(encoded), (char) => char.charCodeAt(0))).toEqual(bytes)
  })
})

describe('import dialog navigation', () => {
  it('keeps the pasted text when going back from the review', async () => {
    const { client } = setup()
    client.previewOpenPgpImport.mockResolvedValue(lockedPreview)
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '密钥文本' }), 'pasted block')
    await userEvent.click(within(dialog).getByRole('button', { name: '继续' }))
    await userEvent.click(await within(dialog).findByRole('button', { name: '返回' }))
    expect(within(dialog).getByRole('textbox', { name: '密钥文本' })).toHaveValue('pasted block')
  })

  it('lets the user select a candidate fingerprint without toggling its checkbox', async () => {
    const { client } = setup()
    client.previewOpenPgpImport.mockResolvedValue(lockedPreview)
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '导入密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '导入 OpenPGP 密钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '密钥文本' }), 'pasted block')
    await userEvent.click(within(dialog).getByRole('button', { name: '继续' }))

    const checkbox = await within(dialog).findByRole('checkbox', { name: 'Lin Chen <lin@example.com>' })
    const fingerprint = within(dialog).getByText(formatFingerprint(FINGERPRINT))
    expect(checkbox).toBeChecked()
    expect(fingerprint).toHaveClass('select-all')

    await userEvent.click(fingerprint)
    expect(checkbox).toBeChecked()

    await userEvent.click(within(dialog).getByText('Lin Chen <lin@example.com>'))
    expect(checkbox).not.toBeChecked()
  })
})

describe('creating a key', () => {
  it('creates a key for an own address with the chosen settings', async () => {
    const { client, initial } = setup()
    client.generateOpenPgpKey.mockResolvedValue({ fingerprint: FINGERPRINT, state: { ...initial, keys: [ownKey()] } })
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '创建密钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '创建 OpenPGP 密钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '名称' }), 'Lin Chen')
    await userEvent.click(within(dialog).getByRole('button', { name: '创建密钥' }))
    await waitFor(() => expect(client.generateOpenPgpKey).toHaveBeenCalledWith({
      address: 'lin@example.com', name: 'Lin Chen', algorithm: 'curve25519', expiresInDays: 1095,
    }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('keeps the dialog open with the reason when it fails', async () => {
    const { client } = setup()
    client.generateOpenPgpKey.mockRejectedValue(new MailxClientError({ code: 'validation', message: 'x', field: 'name' }))
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '创建密钥…' }))
    const dialog = await screen.findByRole('dialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '创建密钥' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('无法创建密钥')
  })
})

describe('personal key defaults', () => {
  it('turns encryption and signing on for new messages from an address', async () => {
    const { client, initial } = setup({
      keys: [ownKey()],
      senderKeys: [{ address: 'lin@example.com', fingerprint: FINGERPRINT, encryptByDefault: false, signByDefault: false }],
    })
    client.setOpenPgpSenderDefaults.mockResolvedValue({ ...initial, keys: [ownKey()], senderKeys: [{ address: 'lin@example.com', fingerprint: FINGERPRINT, encryptByDefault: true, signByDefault: false }] })
    await userEvent.click(await screen.findByRole('switch', { name: '新邮件默认加密' }))
    await waitFor(() => expect(client.setOpenPgpSenderDefaults).toHaveBeenCalledWith({ address: 'lin@example.com', encryptByDefault: true, signByDefault: false }))
    await waitFor(() => expect(screen.getByRole('switch', { name: '新邮件默认加密' })).toBeChecked())
  })

  it('shows no defaults for an address without a personal key', async () => {
    setup({ keys: [ownKey()] })
    await screen.findByRole('combobox', { name: 'lin@example.com' })
    expect(screen.queryByRole('switch')).not.toBeInTheDocument()
  })
})

describe('managing an own key', () => {
  it('offers expiry, backup and revoke only for keys with a secret key', async () => {
    setup({ keys: [key()] })
    await expandKeyManager()
    await openKey()
    expect(screen.queryByRole('button', { name: '备份私钥…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '吊销…' })).not.toBeInTheDocument()
  })

  it('changes the expiry', async () => {
    const { client, initial } = setup({ keys: [ownKey()] })
    client.setOpenPgpExpiry.mockResolvedValue({ ...initial, keys: [ownKey()] })
    await expandKeyManager()
    await openKey()
    await userEvent.click(screen.getByRole('button', { name: '更改有效期…' }))
    const dialog = await screen.findByRole('dialog', { name: '更改有效期' })
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.setOpenPgpExpiry).toHaveBeenCalledWith({ fingerprint: FINGERPRINT, expiresInDays: 1095 }))
  })

  it('revokes with a reason after an explicit confirmation', async () => {
    const { client, initial } = setup({ keys: [ownKey()] })
    client.revokeOpenPgpKey.mockResolvedValue({ ...initial, keys: [ownKey({ status: 'revoked' })] })
    await expandKeyManager()
    await openKey()
    await userEvent.click(screen.getByRole('button', { name: '吊销…' }))
    const dialog = await screen.findByRole('dialog', { name: '吊销这个密钥？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '吊销密钥' }))
    await waitFor(() => expect(client.revokeOpenPgpKey).toHaveBeenCalledWith({ fingerprint: FINGERPRINT, reason: 'retired', confirm: true }))
  })

  it('backs up only with a long enough, repeated passphrase', async () => {
    const { client } = setup({ keys: [ownKey()] })
    await expandKeyManager()
    await openKey()
    await userEvent.click(screen.getByRole('button', { name: '备份私钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '备份私钥' })
    const save = within(dialog).getByRole('button', { name: '保存备份…' })
    await userEvent.type(within(dialog).getByLabelText('备份密码'), 'short')
    expect(save).toBeDisabled()
    await userEvent.type(within(dialog).getByLabelText('备份密码'), ' but now long')
    await userEvent.type(within(dialog).getByLabelText('再次输入密码'), 'different')
    expect(within(dialog).getByText('两次输入的密码不一致。')).toBeInTheDocument()
    expect(save).toBeDisabled()
    await userEvent.clear(within(dialog).getByLabelText('再次输入密码'))
    await userEvent.type(within(dialog).getByLabelText('再次输入密码'), 'short but now long')
    await userEvent.click(save)
    await waitFor(() => expect(client.saveOpenPgpSecretKeyBackup).toHaveBeenCalledWith({ fingerprint: FINGERPRINT, passphrase: 'short but now long' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('keeps the backup dialog open when the save dialog is cancelled', async () => {
    const { client } = setup({ keys: [ownKey()] })
    client.saveOpenPgpSecretKeyBackup.mockResolvedValue({ status: 'cancelled' })
    await expandKeyManager()
    await openKey()
    await userEvent.click(screen.getByRole('button', { name: '备份私钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '备份私钥' })
    await userEvent.type(within(dialog).getByLabelText('备份密码'), 'long enough phrase')
    await userEvent.type(within(dialog).getByLabelText('再次输入密码'), 'long enough phrase')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存备份…' }))
    await waitFor(() => expect(client.saveOpenPgpSecretKeyBackup).toHaveBeenCalled())
    expect(screen.getByRole('dialog', { name: '备份私钥' })).toBeInTheDocument()
  })
})

describe('finding a key online', () => {
  it('previews a found key and imports it', async () => {
    const { client, initial } = setup()
    const found = key({ userIds: [{ value: 'Mei <mei@example.org>', name: 'Mei', email: 'mei@example.org', primary: true, revoked: false }] })
    client.lookupOpenPgpKey.mockResolvedValue({
      status: 'found', source: 'wkd', armored: '-----BEGIN PGP PUBLIC KEY BLOCK-----',
      preview: { candidates: [{ key: found, secretLocked: false, existing: 'none' }], skipped: 0 },
    })
    client.importOpenPgpKeys.mockResolvedValue({ outcomes: [{ fingerprint: FINGERPRINT, change: 'added', secretAdded: false }], state: { ...initial, keys: [found] } })
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '在线查找公钥…' }))
    const dialog = await screen.findByRole('dialog', { name: '在线查找公钥' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '邮箱地址' }), 'mei@example.org')
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '搜索' })).toBeEnabled())
    await userEvent.click(within(dialog).getByRole('button', { name: '搜索' }))
    await waitFor(() => expect(client.lookupOpenPgpKey).toHaveBeenCalledWith({ accountId: exampleAccount().id, address: 'mei@example.org' }))
    expect(await within(dialog).findByText('Mei <mei@example.org>')).toBeInTheDocument()
    expect(within(dialog).getByText('由该地址所属的域名发布')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '导入' }))
    await waitFor(() => expect(client.importOpenPgpKeys).toHaveBeenCalledWith({
      source: { kind: 'armored', text: '-----BEGIN PGP PUBLIC KEY BLOCK-----' }, fingerprints: [FINGERPRINT], passphrase: null,
    }))
  })

  it('says when nothing was found', async () => {
    const { client } = setup()
    client.lookupOpenPgpKey.mockResolvedValue({ status: 'notFound' })
    await expandKeyManager()
    await userEvent.click(await screen.findByRole('button', { name: '在线查找公钥…' }))
    const dialog = await screen.findByRole('dialog')
    await userEvent.type(within(dialog).getByRole('textbox', { name: '邮箱地址' }), 'nobody@example.org')
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '搜索' })).toBeEnabled())
    await userEvent.click(within(dialog).getByRole('button', { name: '搜索' }))
    expect(await within(dialog).findByText('没有找到 nobody@example.org 的公钥。')).toBeInTheDocument()
    expect(client.importOpenPgpKeys).not.toHaveBeenCalled()
  })
})
