import { describe, expect, it } from 'vitest'
import type { Account, DefaultNetworkRoute, SyncFailure } from '@/generated/accounts'
import { exampleAccount } from './test-fixtures'
import { isRouteFailure, isVerifiableFailure, syncFailureHint, syncFailureHintText } from './sync-guidance'

function failure(code: SyncFailure['code']): SyncFailure {
  return { code, message: '', detail: null, willRetry: true }
}

const socks: Account['route'] = {
  kind: 'custom',
  proxyKind: 'socks5',
  host: '127.0.0.1',
  port: 7897,
  dns: 'proxy',
  imageProxyDns: false,
  authentication: null,
}

const oauthEndpoint = { id: 'oauth-1', generation: 1, credentialConfigured: true, trust: 'trusted' as const }

const oauthImapAccount: Account = exampleAccount({
  emailAddress: 'me@gmail.com',
  providerId: 'gmail',
  imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: 'me@gmail.com' },
  smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit', username: 'me@gmail.com' },
  authentication: {
    kind: 'oauth2',
    configuration: {
      providerId: 'gmail',
      issuer: 'https://accounts.google.com',
      clientRegistrationId: 'registration',
      authorizationSubject: 'subject',
      targetMailboxResource: null,
    },
    state: 'connected',
    imap: oauthEndpoint,
    smtp: oauthEndpoint,
  },
})

const passwordImapAccount: Account = exampleAccount({
  emailAddress: 'lin@icloud.com',
  providerId: 'icloud',
  imap: { host: 'imap.mail.me.com', port: 993, tls: 'implicit', username: 'lin@icloud.com' },
  smtp: { host: 'smtp.mail.me.com', port: 587, tls: 'startTls', username: 'lin@icloud.com' },
})

function omitImapSmtp(account: Account) {
  const copy = { ...(account as Record<string, unknown>) }
  delete copy.imap
  delete copy.smtp
  return copy
}

const pop3Account: Account = {
  ...omitImapSmtp(exampleAccount({ emailAddress: 'old@example.com', providerId: 'pop3' })),
  pop3: { host: 'pop.example.com', port: 995, tls: 'implicit', username: 'old@example.com' },
  smtp: null,
  authentication: { kind: 'pop3', pop3: { credentialConfigured: true, trust: 'trusted' }, smtp: null },
} as unknown as Account

const graphAccount: Account = {
  ...omitImapSmtp(exampleAccount({ emailAddress: 'lin@outlook.com', providerId: 'microsoft-personal' })),
  backend: 'graph',
  authentication: { kind: 'oauth2', state: 'connected', providerId: 'microsoft-personal' },
} as unknown as Account

const ewsAccount: Account = {
  ...omitImapSmtp(exampleAccount({ emailAddress: 'lin@corp.example', providerId: 'exchange-self-hosted' })),
  ews: { url: 'https://mail.corp.example/EWS/Exchange.asmx', username: 'lin@corp.example', trustedCertificate: null },
  authentication: { kind: 'ewsNtlm', credential: { passwordConfigured: true, trust: 'trusted' } },
} as unknown as Account

const localAccount: Account = {
  ...omitImapSmtp(exampleAccount({ emailAddress: '', providerId: null })),
  authentication: { kind: 'local' },
} as unknown as Account

describe('provider-neutral sync failure guidance', () => {
  it('distinguishes OAuth mail-port accounts from password mail-port accounts via proxy', () => {
    expect(syncFailureHint(failure('tls'), { ...oauthImapAccount, route: socks })).toEqual({
      key: 'accounts:syncGuidanceOAuthMailPortProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'imap.gmail.com:993',
    })
    expect(syncFailureHint(failure('proxy'), { ...passwordImapAccount, route: socks })).toEqual({
      key: 'accounts:syncGuidanceMailPortProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint(failure('timeout'), { ...pop3Account, route: socks })).toEqual({
      key: 'accounts:syncGuidanceMailPortProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'pop.example.com:995',
    })
  })

  it('uses HTTPS proxy guidance for Graph and EWS accounts instead of mail-port advice', () => {
    const graphHint = syncFailureHint(failure('tls'), { ...graphAccount, route: socks })
    expect(graphHint).toEqual({
      key: 'accounts:syncGuidanceHttpsProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'graph.microsoft.com',
    })
    expect(syncFailureHintText(graphHint!)).not.toContain('993')

    const chinaGraphAccount: Account = {
      ...omitImapSmtp(exampleAccount({ emailAddress: 'lin@contoso.partner.onmschina.cn', providerId: 'microsoft-work' })),
      backend: 'graph',
      authentication: {
        kind: 'oauth2',
        state: 'connected',
        configuration: {
          providerId: 'microsoft-work',
          issuer: 'https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0',
          clientRegistrationId: 'ms-cn-byo-v1:pub:organizations:0123456789abcdef',
          customClientId: '11111111-2222-3333-4444-555555555555',
          authorizationSubject: '11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
          targetMailboxResource: 'lin@contoso.partner.onmschina.cn',
        },
        imap: oauthEndpoint,
        smtp: oauthEndpoint,
      },
    } as unknown as Account
    expect(syncFailureHint(failure('tls'), { ...chinaGraphAccount, route: socks })).toEqual({
      key: 'accounts:syncGuidanceHttpsProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'microsoftgraph.chinacloudapi.cn',
    })

    expect(syncFailureHint(failure('proxy'), { ...ewsAccount, route: socks })).toEqual({
      key: 'accounts:syncGuidanceHttpsProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
      target: 'mail.corp.example',
    })
  })

  it('resolves inherited routes from the application default route including IPv6 proxies', () => {
    const ipv6Proxy: DefaultNetworkRoute = {
      kind: 'custom',
      proxyKind: 'httpConnect',
      host: '::1',
      port: 7890,
      username: '',
      imageProxyDns: false,
    }
    expect(syncFailureHint(failure('timeout'), { ...oauthImapAccount, route: { kind: 'inherit' } }, ipv6Proxy)).toEqual({
      key: 'accounts:syncGuidanceOAuthMailPortProxy',
      proxy: 'HTTP [::1]:7890',
      target: 'imap.gmail.com:993',
    })
    expect(syncFailureHint(failure('network'), { ...passwordImapAccount, route: { kind: 'inherit' } }, { kind: 'direct' })).toEqual({
      key: 'accounts:syncGuidanceDirect',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint(failure('tls'), { ...oauthImapAccount, route: { kind: 'inherit' } }, { kind: 'system' })).toEqual({
      key: 'accounts:syncGuidanceOAuthMailPortSystem',
      target: 'imap.gmail.com:993',
    })
    expect(syncFailureHint(failure('tls'), { ...passwordImapAccount, route: { kind: 'inherit' } }, { kind: 'system' })).toEqual({
      key: 'accounts:syncGuidanceSystem',
      target: 'imap.mail.me.com:993',
    })
    const ipv6Imap = exampleAccount({
      imap: { host: '::1', port: 993, tls: 'implicit', username: 'lin@example.com' },
    })
    expect(syncFailureHint(failure('tls'), { ...ipv6Imap, route: { kind: 'direct' } })).toEqual({
      key: 'accounts:syncGuidanceDirect',
      target: '[::1]:993',
    })
  })

  it('separates certificate failures from route failures and leaves auth/local accounts clean', () => {
    expect(syncFailureHint(failure('certificate'), passwordImapAccount)).toEqual({
      key: 'accounts:syncGuidanceCertificate',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint({ ...failure('certificate'), certificateProblem: 'expired' }, passwordImapAccount)).toEqual({
      key: 'accounts:syncGuidanceCertificateTemporal',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint({ ...failure('certificate'), certificateProblem: 'notYetValid' }, passwordImapAccount)).toEqual({
      key: 'accounts:syncGuidanceCertificateTemporal',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint({ ...failure('certificate'), certificateProblem: 'revoked' }, passwordImapAccount)).toEqual({
      key: 'accounts:syncGuidanceCertificateSerious',
      target: 'imap.mail.me.com:993',
    })
    expect(syncFailureHint({ ...failure('certificate'), certificateProblem: 'untrustedIssuer' }, passwordImapAccount)).toEqual({
      key: 'accounts:syncGuidanceCertificate',
      target: 'imap.mail.me.com:993',
    })
    expect(isRouteFailure('proxy')).toBe(true)
    expect(isRouteFailure('certificate')).toBe(false)
    expect(isVerifiableFailure('certificate')).toBe(true)
    expect(isVerifiableFailure('authentication')).toBe(false)
    expect(syncFailureHint(failure('authentication'), { ...passwordImapAccount, route: socks })).toBeNull()
    expect(syncFailureHint(failure('providerPolicy'), { ...passwordImapAccount, route: socks })).toBeNull()
    expect(syncFailureHint(failure('tls'), localAccount)).toBeNull()
  })
})
