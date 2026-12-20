import { describe, expect, it } from 'vitest'
import type { Account, DefaultNetworkRoute, SyncFailure } from '@/generated/accounts'
import { exampleAccount } from './test-fixtures'
import { syncFailureHint } from './sync-guidance'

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

const gmail = exampleAccount({
  emailAddress: 'me@gmail.com',
  providerId: 'gmail',
  imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: 'me@gmail.com' },
  smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit', username: 'me@gmail.com' },
})

describe('sync failure guidance', () => {
  it('explains Gmail proxy TLS failures with the proxy address', () => {
    expect(syncFailureHint(failure('tls'), { ...gmail, route: socks })).toEqual({
      key: 'accounts:syncGuidanceGmailProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
    })
  })

  it('resolves an inherited Gmail route from the app default route', () => {
    const proxy: DefaultNetworkRoute = {
      kind: 'custom',
      proxyKind: 'httpConnect',
      host: '::1',
      port: 7890,
      username: '',
      imageProxyDns: false,
    }
    expect(syncFailureHint(failure('timeout'), { ...gmail, route: { kind: 'inherit' } }, proxy)).toEqual({
      key: 'accounts:syncGuidanceGmailProxy',
      proxy: 'HTTP [::1]:7890',
    })
    expect(syncFailureHint(failure('network'), { ...gmail, route: { kind: 'inherit' } }, { kind: 'direct' })).toEqual({
      key: 'accounts:syncGuidanceGmailDirect',
    })
    expect(syncFailureHint(failure('tls'), { ...gmail, route: { kind: 'inherit' } }, { kind: 'system' })).toEqual({
      key: 'accounts:syncGuidanceGmailDefault',
    })
  })

  it('recognizes Gmail by host even without a provider id', () => {
    expect(syncFailureHint(failure('tls'), { ...gmail, providerId: null, route: { kind: 'direct' } })).toEqual({
      key: 'accounts:syncGuidanceGmailDirect',
    })
  })

  it('explains proxy failures for other providers only on connection codes', () => {
    const account = exampleAccount({ route: socks })
    expect(syncFailureHint(failure('tls'), account)).toEqual({
      key: 'accounts:syncGuidanceProxy',
      proxy: 'SOCKS5 127.0.0.1:7897',
    })
    expect(syncFailureHint(failure('authentication'), account)).toBeNull()
    expect(syncFailureHint(failure('tls'), { ...account, route: { kind: 'direct' } })).toBeNull()
  })
})
