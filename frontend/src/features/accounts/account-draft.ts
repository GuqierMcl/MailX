import { t } from '@/i18n'
import type { Account, AuthenticationMode, ConnectionConfig, ConnectionInput, Pop3Connection, ProxyKind, RouteInput, SecretUpdate } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { savedMicrosoftCustomTenant } from './microsoft-cloud'
import { providerEmailRequired, type MailProvider } from './providers'

export type ConnectionDraft = Omit<ConnectionConfig, 'port'> & { port: string; plaintextApproval?: string }
export type SecretDraft = { replace: boolean; value: string }
type Protocol = 'imap' | 'smtp' | 'pop3'
/** Protocols whose defaults a provider preset can describe. */
type PresetProtocol = 'imap' | 'smtp'
type EndpointField = 'host' | 'port' | 'tls'

// Transient connection form state, intentionally distinct from the Rust-generated wire types.
export type AccountDraft = {
  emailAddress: string
  /** Only used by the separate Exchange form; never interpreted by IMAP/SMTP. */
  ews?: {
    url: string
    username: string
    manual: boolean
    /** The trusted certificate of this exact URL; dropped when the URL changes. */
    trustedCertificate?: string
    /** The plain `http` URL whose missing encryption the user confirmed. */
    plaintextUrl?: string
  }
  imap: ConnectionDraft
  smtp: ConnectionDraft
  /** Only used by the POP3 form; the optional outgoing server lives in `smtp`. */
  pop3: ConnectionDraft
  /** Whether a new POP3 account also sends through SMTP. */
  pop3Smtp: boolean
  /**
   * One-time: mark the mail already on the server read when the account's
   * first complete sync finishes. Off unless the user asks.
   */
  pop3MarkHistoryRead: boolean
  /** Track explicit edits only for new presets with domain-specific defaults. */
  endpointOverrides?: Partial<Record<Protocol, Partial<Record<EndpointField, true>>>>
  mode: AuthenticationMode
  sharedPassword: SecretDraft
  imapPassword: SecretDraft
  smtpPassword: SecretDraft
  /** The receiving password of a POP3 account. */
  pop3Password: SecretDraft
  /** Optional user-supplied OAuth client ID (Gmail BYO OAuth or Microsoft 21Vianet BYO OAuth). */
  oauthClientId: string
  /** Transient user-supplied OAuth client secret; cleared by `clearSecrets`. */
  oauthClientSecret: string
  /** Optional Microsoft 21Vianet tenant UUID or domain (`organizations` when blank). */
  oauthTenant: string
  routeKind: ConnectionInput['route']['kind']
  proxyKind: ProxyKind
  proxyHost: string
  proxyPort: string
  proxyAuth: boolean
  proxyUsername: string
  proxyPassword: SecretDraft
  imageProxyDns: boolean
  confirmImageProxyDns: boolean
}

function endpointKey(host: string, port: string) {
  return JSON.stringify([host.trim().toLowerCase(), port.trim()])
}

export function savedEndpointDraft({ host, port, username, tls, trustedCertificate }: ConnectionConfig): ConnectionDraft {
  return {
    host, port: String(port), username, tls, trustedCertificate,
    ...(tls === 'none' && { plaintextApproval: endpointKey(host, String(port)) }),
  }
}

export function needsPlaintextApproval(endpoint: ConnectionDraft) {
  return endpoint.tls === 'none' && endpoint.plaintextApproval !== endpointKey(endpoint.host, endpoint.port)
}

export function initialDraft(account: Account | null, provider?: MailProvider): AccountDraft {
  const password = account?.authentication.kind === 'password' ? account.authentication : null
  const pop3Auth = account?.authentication.kind === 'pop3' ? account.authentication : null
  const proxy = account?.route.kind === 'custom' ? account.route : null
  const secret = (configured?: boolean): SecretDraft => ({ replace: !configured, value: '' })
  const savedPop3 = account && 'pop3' in account ? savedEndpointDraft(account.pop3) : null
  return {
    emailAddress: account?.emailAddress ?? '',
    imap: account && 'imap' in account ? savedEndpointDraft(account.imap) : { host: '', tls: 'implicit', ...provider?.preset?.imap, port: String(provider?.preset?.imap.port ?? 993), username: '' },
    // POP3 keeps its own endpoint; `smtp` is only filled in when the account may send.
    smtp: account && 'smtp' in account && account.smtp
      ? savedEndpointDraft(account.smtp)
      : { host: '', tls: 'implicit', ...provider?.preset?.smtp, port: String(provider?.preset?.smtp.port ?? 465), username: '' },
    pop3: savedPop3 ?? { host: '', tls: 'implicit', port: '995', username: '' },
    pop3Smtp: Boolean(account && 'pop3' in account && account.smtp),
    pop3MarkHistoryRead: Boolean(account && 'pop3' in account && account.pop3.markHistoryReadOnFirstSync),
    ...(!account && provider?.preset?.serversByDomain ? { endpointOverrides: {} } : {}),
    mode: password?.mode ?? 'shared',
    sharedPassword: secret(password?.imap.passwordConfigured),
    imapPassword: secret(password?.imap.passwordConfigured),
    smtpPassword: secret(pop3Auth ? pop3Auth.smtp?.credentialConfigured : password?.smtp.passwordConfigured),
    pop3Password: secret(pop3Auth?.pop3.credentialConfigured),
    oauthClientId: account?.authentication.kind === 'oauth2' ? (account.authentication.configuration.customClientId ?? '') : '',
    oauthClientSecret: '',
    oauthTenant: account?.authentication.kind === 'oauth2' ? savedMicrosoftCustomTenant(account.authentication.configuration.clientRegistrationId) : '',
    routeKind: account?.route.kind ?? 'inherit',
    proxyKind: proxy?.proxyKind ?? 'socks5',
    proxyHost: proxy?.host ?? '',
    proxyPort: String(proxy?.port ?? 1080),
    proxyAuth: proxy?.authentication != null,
    proxyUsername: proxy?.authentication?.username ?? '',
    proxyPassword: secret(proxy?.authentication?.passwordConfigured),
    imageProxyDns: proxy?.imageProxyDns ?? false,
    confirmImageProxyDns: false,
  }
}

/** An image permission follows only the proxy identity the user selected. */
export function changeDraft<K extends keyof AccountDraft>(draft: AccountDraft, key: K, value: AccountDraft[K]): AccountDraft {
  const changed = { ...draft, [key]: value }
  if (key === 'imageProxyDns') {
    changed.confirmImageProxyDns = value === true
  } else if (['routeKind', 'proxyKind', 'proxyHost', 'proxyPort', 'proxyAuth', 'proxyUsername'].includes(key) && value !== draft[key]) {
    changed.imageProxyDns = false
    changed.confirmImageProxyDns = false
  }
  return changed
}

/** A trusted certificate belongs to one server address and port, over TLS; changing any of them drops it. */
export function changeEndpoint<K extends keyof ConnectionDraft>(previous: ConnectionDraft, field: K, value: ConnectionDraft[K]): ConnectionDraft {
  const server: ConnectionDraft = { ...previous, [field]: value }
  if (field === 'tls') {
    if (value === 'none') server.plaintextApproval = endpointKey(server.host, server.port)
    else delete server.plaintextApproval
  }
  if (field !== 'username' && field !== 'trustedCertificate' && value !== previous[field]) delete server.trustedCertificate
  return server
}

export function changeDraftServer<K extends keyof ConnectionDraft>(draft: AccountDraft, protocol: Protocol, field: K, value: ConnectionDraft[K]): AccountDraft {
  const server = changeEndpoint(draft[protocol], field, value)
  const next = { ...draft, [protocol]: server }
  if (draft.endpointOverrides && field !== 'username' && field !== 'trustedCertificate') {
    next.endpointOverrides = { ...draft.endpointOverrides, [protocol]: { ...draft.endpointOverrides[protocol], [field]: true } }
  }
  return next
}

function emailDomain(emailAddress: string): string | undefined {
  return /^[^\s@]+@([^\s@]+)$/.exec(emailAddress.trim())?.[1].toLowerCase()
}

/** Domain-based defaults never change saved connections or explicit field edits. */
export function draftServer(draft: AccountDraft, protocol: PresetProtocol, newProvider?: MailProvider): ConnectionDraft {
  const value = draft[protocol]
  const preset = newProvider?.preset
  if (!preset) return value
  if (preset.fixedEndpoint) {
    return { ...value, ...preset[protocol], port: String(preset[protocol].port) }
  }
  if (!preset.serversByDomain) return value
  const domain = emailDomain(draft.emailAddress)
  const defaults = (domain && preset.domains.includes(domain) ? preset.serversByDomain[domain] ?? preset : preset)[protocol]
  const overrides = draft.endpointOverrides?.[protocol]
  return {
    ...value,
    host: overrides?.host ? value.host : defaults.host,
    port: overrides?.port ? value.port : String(defaults.port),
    tls: overrides?.tls ? value.tls : defaults.tls,
  }
}

function validOrganizationAddress(address: string, domain: string): boolean {
  // Match core's text and DNS hostname checks; leave mailbox naming and hosting
  // rules to the provider. The address never determines the server endpoint.
  const hostname = domain.replace(/\.+$/, '')
  return new TextEncoder().encode(address).length <= 320 && !/\p{Cc}/u.test(address)
    && hostname.length <= 253
    && hostname.split('.').every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label))
}

export function clearSecrets(draft: AccountDraft): AccountDraft {
  return {
    ...draft,
    sharedPassword: { ...draft.sharedPassword, value: '' },
    imapPassword: { ...draft.imapPassword, value: '' },
    smtpPassword: { ...draft.smtpPassword, value: '' },
    proxyPassword: { ...draft.proxyPassword, value: '' },
    oauthClientSecret: '',
  }
}

function invalid(field: string, message: string): never {
  throw new MailxClientError({ code: 'validation', field, message })
}

function port(value: string, field: string): number {
  if (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > 65535) {
    invalid(field, t('accounts:invalidPort'))
  }
  return Number(value)
}

function host(value: string, field: string): string {
  const result = value.trim()
  if (!result || /[\s/@?#]/.test(result) || result.includes('://')) {
    invalid(field, t('accounts:invalidHost'))
  }
  return result
}

export function connection(value: ConnectionDraft, protocol: Protocol, emailAddress: string): ConnectionConfig {
  // Use Unicode White_Space plus U+FEFF at both the JS and Rust input boundaries.
  const username = value.username.replace(/^[\s\u0085]+|[\s\u0085]+$/g, '') || emailAddress
  const endpoint = { host: host(value.host, `${protocol}.host`), port: port(value.port, `${protocol}.port`), username,
    tls: value.tls, ...(value.trustedCertificate && { trustedCertificate: value.trustedCertificate }) }
  if (needsPlaintextApproval(value)) invalid(`${protocol}.tls`, t('accounts:plaintextWarning'))
  return endpoint
}

/**
 * A POP3 receive endpoint keeps its saved server-copy policy: this form edits
 * the connection, not what happens to the server's copy afterwards.
 *
 * A local delete can only mean a server delete when the server copy is being
 * deleted anyway, so a "keep forever" account never submits that combination;
 * the settings screen explains the same rule where the user meets it.
 */
export function pop3Connection(
  value: ConnectionDraft,
  emailAddress: string,
  saved: Pop3Connection | null,
  markHistoryRead = saved?.markHistoryReadOnFirstSync ?? false,
): Pop3Connection {
  const endpoint = connection(value, 'pop3', emailAddress)
  const leaveOnServer = saved?.leaveOnServer ?? 'keepForever'
  return {
    ...endpoint,
    leaveOnServer,
    ...(saved?.leaveOnServerDays != null ? { leaveOnServerDays: saved.leaveOnServerDays } : {}),
    deleteOnServerWhenDeletedLocally: leaveOnServer === 'keepForever'
      ? false
      : saved?.deleteOnServerWhenDeletedLocally ?? false,
    markHistoryReadOnFirstSync: markHistoryRead,
  }
}

/** Whether the draft describes a POP3 mailbox: the chosen entry or the saved account decide. */
export function isPop3Draft(account: Account | null, provider?: MailProvider): boolean {
  return provider?.connectionKind === 'pop3' || Boolean(account && 'pop3' in account)
}

export function secret(value: SecretDraft, field: string): SecretUpdate {
  if (!value.replace) return { action: 'keep' }
  if (!value.value) invalid(field, t('accounts:passwordRequired'))
  return { action: 'replace', value: value.value }
}

/** Validates the draft into a connection; throws a field error for the first problem. */
export function draftToConnection(draft: AccountDraft, account: Account | null, provider?: MailProvider): ConnectionInput {
  const emailAddress = draft.emailAddress.trim()
  const domain = emailDomain(emailAddress)
  if (!domain) invalid('emailAddress', t('accounts:invalidEmail'))
  const newProvider = account ? undefined : provider
  const preset = newProvider?.preset
  if (provider && preset) {
    if (preset.domains === 'organization') {
      if (!validOrganizationAddress(emailAddress, domain)) invalid('emailAddress', providerEmailRequired(provider))
    } else if (preset.validateDomain) {
      const domainError = preset.validateDomain(domain)
      if (domainError) invalid('emailAddress', domainError)
    } else if (!preset.domains.includes(domain)) {
      invalid('emailAddress', providerEmailRequired(provider))
    }
  }
  const route = draftToRoute(draft)
  const providerId = account ? account.providerId : provider?.id ?? null
  if (isPop3Draft(account, provider)) {
    const saved = account && 'pop3' in account ? account.pop3 : null
    const pop3 = pop3Connection(draft.pop3, emailAddress, saved, draft.pop3MarkHistoryRead)
    // Without an outgoing server the account is receive-only; the outbox never starts.
    const smtp = draft.pop3Smtp ? connection(draft.smtp, 'smtp', emailAddress) : null
    return {
      emailAddress, providerId, backend: 'pop3', pop3,
      ...(smtp ? { smtp } : {}),
      authentication: {
        kind: 'password', mode: 'pop3',
        password: secret(draft.pop3Password, 'pop3Password'),
        smtpPassword: smtp ? secret(draft.smtpPassword, 'smtpPassword') : null,
      },
      route,
    }
  }
  const imap = connection(draftServer(draft, 'imap', newProvider), 'imap', emailAddress)
  const smtp = connection(draftServer(draft, 'smtp', newProvider), 'smtp', emailAddress)
  const authentication: ConnectionInput['authentication'] = account?.authentication.kind === 'oauth2'
    ? { kind: 'oauth2', configuration: account.authentication.configuration }
    : draft.mode === 'shared'
    ? { kind: 'password', mode: 'shared', password: secret(draft.sharedPassword, 'sharedPassword') }
    : { kind: 'password', mode: 'separate', imapPassword: secret(draft.imapPassword, 'imapPassword'), smtpPassword: secret(draft.smtpPassword, 'smtpPassword') }
  return { emailAddress, providerId, imap, smtp, authentication, route }
}

/** The network route a draft describes. Sign-in has a route but no servers or address yet. */
export function draftToRoute(draft: AccountDraft): RouteInput {
  let route: RouteInput = { kind: draft.routeKind === 'inherit' ? 'inherit' : 'direct' }
  if (draft.routeKind === 'custom') {
    if (draft.proxyAuth && !draft.proxyUsername.trim()) invalid('proxyUsername', t('accounts:proxyUsernameRequired'))
    route = {
      kind: 'custom', proxyKind: draft.proxyKind,
      host: host(draft.proxyHost, 'proxyHost'), port: port(draft.proxyPort, 'proxyPort'), dns: 'proxy',
      imageProxyDns: draft.imageProxyDns, confirmImageProxyDns: draft.confirmImageProxyDns,
      authentication: draft.proxyAuth ? { username: draft.proxyUsername.trim(), password: secret(draft.proxyPassword, 'proxyPassword') } : null,
    }
  }
  return route
}
