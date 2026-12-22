import type {
  DeleteOpenPgpKeyRequest,
  ExportOpenPgpSecretKeyRequest,
  GenerateOpenPgpKeyRequest,
  ImportOpenPgpKeysRequest,
  LookupOpenPgpKeyRequest,
  OpenPgpComposeStatus,
  OpenPgpComposeStatusRequest,
  OpenPgpGenerateResult,
  OpenPgpImportPreview,
  OpenPgpImportResult,
  OpenPgpKeyAlgorithm,
  OpenPgpKeyInfo,
  OpenPgpKeySource,
  OpenPgpLookupResult,
  OpenPgpSenderKey,
  OpenPgpState,
  RevokeOpenPgpKeyRequest,
  SetOpenPgpExpiryRequest,
  SetOpenPgpSenderDefaultsRequest,
  SetOpenPgpSenderKeyRequest,
} from '@/generated/accounts'
import { MailxClientError } from './mailx-client'

const DAY_MS = 86_400_000
const IS_TEST_ENV = import.meta.env.MODE === 'test'

function hashText(text: string): string {
  let hash = 0x811c9dc5
  for (let index = 0; index < text.length; index += 1) hash = Math.imul(hash ^ text.charCodeAt(index), 0x01000193) >>> 0
  return hash.toString(16).toUpperCase().padStart(8, '0').repeat(5)
}

function algorithmLabel(algorithm: OpenPgpKeyAlgorithm): [string, string] {
  switch (algorithm) {
    case 'curve25519': return ['EdDSA Ed25519', 'ECDH Curve25519']
    case 'rsa3072': return ['RSA 3072', 'RSA 3072']
    case 'rsa4096': return ['RSA 4096', 'RSA 4096']
  }
}

function makeKey(fingerprint: string, userId: { name: string | null; email: string }, options: {
  secret: boolean
  algorithm?: OpenPgpKeyAlgorithm
  expiresAt?: string | null
}): OpenPgpKeyInfo {
  const now = new Date().toISOString()
  const [primary, sub] = algorithmLabel(options.algorithm ?? 'curve25519')
  const value = userId.name ? `${userId.name} <${userId.email}>` : `<${userId.email}>`
  const expiresAt = options.expiresAt ?? null
  return {
    fingerprint,
    keyId: fingerprint.slice(24),
    version: 4,
    algorithm: primary,
    createdAt: now,
    expiresAt,
    status: 'valid',
    userIds: [{ value, name: userId.name, email: userId.email, primary: true, revoked: false }],
    subkeys: [{
      fingerprint: fingerprint.split('').reverse().join(''), keyId: fingerprint.slice(0, 16), algorithm: sub,
      createdAt: now, expiresAt, status: 'valid', canEncrypt: true, canSign: false, canAuthenticate: false,
    }],
    canEncrypt: true,
    canSign: true,
    hasSecret: options.secret,
    importedAt: null,
  }
}

/**
 * Browser-preview stand-in for the OpenPGP key manager. It cannot read or
 * make real keys: a pasted block becomes one made-up key whose fingerprint is
 * derived from the text (secret when the block says PRIVATE), generated keys
 * are made up the same way, and online lookups find a key only for addresses
 * at `example.com`. The passphrase `wrong` is rejected so the error path can
 * be tried.
 */
export function createMockOpenPgp(ownAddresses: () => string[]) {
  const keys = new Map<string, OpenPgpKeyInfo>()
  const senderKeys = new Map<string, OpenPgpSenderKey>()

  const state = (): OpenPgpState => ({
    keys: [...keys.values()].sort((a, b) => Number(b.hasSecret) - Number(a.hasSecret)),
    ownAddresses: [...new Set(ownAddresses().map((address) => address.toLowerCase()))].sort(),
    senderKeys: [...senderKeys.values()].sort((a, b) => a.address.localeCompare(b.address)),
  })

  const validation = (field: string) => new MailxClientError({ code: 'validation', message: '配置参数无效，请检查标记的字段。', field })
  const notFound = () => new MailxClientError({ code: 'notFound', message: '账号不存在。', field: null })

  const read = (source: OpenPgpKeySource) => {
    const text = source.kind === 'armored' ? source.text : atob(source.base64)
    if (!text.includes('-----BEGIN PGP')) {
      throw new MailxClientError({ code: 'openPgpNoKeys', message: '没有找到可用的 OpenPGP 密钥。', field: null })
    }
    const named = /<([^<>\s]+@[^<>\s]+)>/.exec(text)?.[1]?.toLowerCase()
    const secret = text.includes('PRIVATE KEY')
    const key = makeKey(hashText(text), { name: named ? null : 'Preview Key', email: named ?? 'preview@example.com' }, { secret })
    return { key, secretLocked: secret && !text.includes('UNPROTECTED') }
  }

  const ownKey = (fingerprint: string) => {
    const key = keys.get(fingerprint)
    if (!key) throw notFound()
    if (!key.hasSecret) throw validation('fingerprint')
    return key
  }

  const daysFromNow = (days: number | null) => days === null ? null : new Date(Date.now() + days * DAY_MS).toISOString()

  return {
    async openPgpState() { return state() },
    async previewOpenPgpImport(source: OpenPgpKeySource): Promise<OpenPgpImportPreview> {
      const { key, secretLocked } = read(source)
      const known = keys.get(key.fingerprint)
      return {
        candidates: [{ key, secretLocked, existing: known ? (known.hasSecret ? 'secret' : 'public') : 'none' }],
        skipped: 0,
      }
    },
    async importOpenPgpKeys(request: ImportOpenPgpKeysRequest): Promise<OpenPgpImportResult> {
      const { key, secretLocked } = read(request.source)
      if (!request.fingerprints.map((value) => value.toUpperCase()).includes(key.fingerprint)) throw validation('fingerprints')
      const known = keys.get(key.fingerprint)
      if (secretLocked && !known?.hasSecret) {
        if (!request.passphrase) throw new MailxClientError({ code: 'openPgpPassphraseRequired', message: '这个私钥受密码保护，请输入密码。', field: null })
        if (request.passphrase === 'wrong') throw new MailxClientError({ code: 'openPgpWrongPassphrase', message: '密码不正确，无法解锁私钥。', field: null })
      }
      const secretAdded = key.hasSecret && !known?.hasSecret
      keys.set(key.fingerprint, { ...key, hasSecret: key.hasSecret || Boolean(known?.hasSecret), importedAt: known?.importedAt ?? new Date().toISOString() })
      return {
        outcomes: [{ fingerprint: key.fingerprint, change: known ? (secretAdded ? 'updated' : 'unchanged') : 'added', secretAdded }],
        state: state(),
      }
    },
    async deleteOpenPgpKey({ fingerprint, confirmSecret }: DeleteOpenPgpKeyRequest) {
      const key = keys.get(fingerprint)
      if (!key) throw notFound()
      if (key.hasSecret && !confirmSecret) throw new MailxClientError({ code: 'confirmationRequired', message: '永久删除前需要确认。', field: null })
      keys.delete(fingerprint)
      for (const [address, bound] of senderKeys) if (bound.fingerprint === fingerprint) senderKeys.delete(address)
      return state()
    },
    async exportOpenPgpPublicKey(fingerprint: string) {
      if (!keys.has(fingerprint)) throw notFound()
      return `-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n${btoa(fingerprint)}\n-----END PGP PUBLIC KEY BLOCK-----\n`
    },
    async setOpenPgpSenderKey({ address, fingerprint }: SetOpenPgpSenderKeyRequest) {
      const normalized = address.trim().toLowerCase()
      if (!state().ownAddresses.includes(normalized)) throw validation('address')
      if (fingerprint === null) senderKeys.delete(normalized)
      else if (keys.get(fingerprint)?.hasSecret && keys.get(fingerprint)?.status !== 'revoked') {
        const current = senderKeys.get(normalized)
        senderKeys.set(normalized, { address: normalized, fingerprint, encryptByDefault: current?.encryptByDefault ?? false, signByDefault: current?.signByDefault ?? false })
      } else throw validation('fingerprint')
      return state()
    },
    async generateOpenPgpKey(request: GenerateOpenPgpKeyRequest): Promise<OpenPgpGenerateResult> {
      const address = request.address.trim().toLowerCase()
      if (!state().ownAddresses.includes(address)) throw validation('address')
      if (/[<>]/.test(request.name)) throw validation('name')
      // Generating a real key takes a moment; so does the preview.
      if (!IS_TEST_ENV) {
        await new Promise((resolve) => setTimeout(resolve, request.algorithm === 'curve25519' ? 300 : 1200))
      }
      const fingerprint = hashText(`${address}:${request.name}:${Date.now()}`)
      keys.set(fingerprint, {
        ...makeKey(fingerprint, { name: request.name.trim() || null, email: address }, {
          secret: true, algorithm: request.algorithm, expiresAt: daysFromNow(request.expiresInDays),
        }),
        importedAt: new Date().toISOString(),
      })
      if (!senderKeys.has(address)) senderKeys.set(address, { address, fingerprint, encryptByDefault: false, signByDefault: false })
      return { fingerprint, state: state() }
    },
    async setOpenPgpExpiry({ fingerprint, expiresInDays }: SetOpenPgpExpiryRequest) {
      const key = ownKey(fingerprint)
      if (key.status === 'revoked') throw validation('fingerprint')
      const expiresAt = daysFromNow(expiresInDays)
      keys.set(fingerprint, { ...key, expiresAt, status: 'valid', subkeys: key.subkeys.map((sub) => ({ ...sub, expiresAt, status: 'valid' })) })
      return state()
    },
    async revokeOpenPgpKey({ fingerprint, confirm }: RevokeOpenPgpKeyRequest) {
      if (!confirm) throw new MailxClientError({ code: 'confirmationRequired', message: '永久删除前需要确认。', field: null })
      const key = ownKey(fingerprint)
      keys.set(fingerprint, { ...key, status: 'revoked', canEncrypt: false, canSign: false })
      for (const [address, bound] of senderKeys) if (bound.fingerprint === fingerprint) senderKeys.delete(address)
      return state()
    },
    async setOpenPgpSenderDefaults({ address, encryptByDefault, signByDefault }: SetOpenPgpSenderDefaultsRequest) {
      const normalized = address.trim().toLowerCase()
      const bound = senderKeys.get(normalized)
      if (!bound) throw validation('address')
      senderKeys.set(normalized, { ...bound, encryptByDefault, signByDefault })
      return state()
    },
    async lookupOpenPgpKey({ address }: LookupOpenPgpKeyRequest): Promise<OpenPgpLookupResult> {
      const normalized = address.trim().toLowerCase()
      if (!/^[^@\s]+@[^@\s]+$/.test(normalized)) throw validation('address')
      if (!IS_TEST_ENV) {
        await new Promise((resolve) => setTimeout(resolve, 400))
      }
      if (!normalized.endsWith('@example.com')) return { status: 'notFound' }
      const armored = `-----BEGIN PGP PUBLIC KEY BLOCK-----\nComment: <${normalized}>\n\n${btoa(normalized)}\n-----END PGP PUBLIC KEY BLOCK-----\n`
      const { key } = read({ kind: 'armored', text: armored })
      const known = keys.get(key.fingerprint)
      return {
        status: 'found',
        source: 'keysOpenpgpOrg',
        armored,
        preview: { candidates: [{ key, secretLocked: false, existing: known ? (known.hasSecret ? 'secret' : 'public') : 'none' }], skipped: 0 },
      }
    },
    async saveOpenPgpSecretKeyBackup({ fingerprint, passphrase }: ExportOpenPgpSecretKeyRequest) {
      ownKey(fingerprint)
      if ([...passphrase].length < 8) throw validation('passphrase')
      return { status: 'downloaded' as const }
    },
    async openPgpComposeStatus({ senderAddress, recipients }: OpenPgpComposeStatusRequest): Promise<OpenPgpComposeStatus> {
      const own = (senderAddress ?? state().ownAddresses[0] ?? '').toLowerCase()
      const bound = senderKeys.get(own)
      const usable = (key: OpenPgpKeyInfo | undefined) => key && key.status === 'valid' && key.canEncrypt
      const seen = new Set<string>()
      return {
        senderKey: bound && usable(keys.get(bound.fingerprint)) ? bound.fingerprint : null,
        encryptByDefault: bound?.encryptByDefault ?? false,
        signByDefault: bound?.signByDefault ?? false,
        recipients: recipients.map((address) => address.trim().toLowerCase()).filter((address) => address && !seen.has(address) && seen.add(address)).map((address) => ({
          address,
          fingerprint: [...keys.values()].find((key) => usable(key) && key.userIds.some((id) => id.email === address))?.fingerprint ?? null,
        })),
      }
    },
  }
}
