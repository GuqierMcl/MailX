import { t } from '@/i18n'
import type {
  DefaultNetworkRoute,
  E2eeBackendConfigInput,
  E2eeBackendSummary,
  RouteConfig,
  ServiceRoute,
} from '@/generated/accounts'

const DEFAULT_GIST_FILENAME = 'mailx-sync.v1.json'
const DEFAULT_REPO_FILE_PATH = 'mailx/mailx-sync.v1.json'

export function formatDefaultRouteSummary(route: DefaultNetworkRoute): string {
  if (route.kind === 'system') return t('settings:networkModeSystem')
  if (route.kind === 'direct') return t('settings:networkModeDirect')
  const kind = route.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP'
  return t('settings:serviceRouteProxySummary', { kind, host: route.host, port: route.port })
}

export function formatServiceRouteSummary(route: ServiceRoute, defaultRoute?: DefaultNetworkRoute): string {
  if (route.kind === 'inherit') {
    return defaultRoute
      ? t('settings:serviceRouteInheritWith', { mode: formatDefaultRouteSummary(defaultRoute) })
      : t('settings:serviceRouteInherit')
  }
  if (route.kind === 'direct') return t('settings:serviceRouteDirect')
  const kind = route.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP'
  return t('settings:serviceRouteProxySummary', { kind, host: route.host, port: route.port })
}

export function formatAccountRouteSummary(value: RouteConfig, defaultNetworkRoute?: DefaultNetworkRoute): string {
  if (value.kind === 'direct') return t('accounts:directConnection')
  if (value.kind === 'inherit') {
    return defaultNetworkRoute
      ? t('accounts:appDefaultDirect', { mode: formatDefaultRouteSummary(defaultNetworkRoute) })
      : t('accounts:appDefaultBare')
  }
  const kind = value.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP CONNECT'
  return t('accounts:proxySummary', {
    kind,
    host: value.host,
    port: value.port,
    authentication: value.authentication ? ` · ${value.authentication.username}` : '',
  })
}

export function backendSummaryToInput(summary: E2eeBackendSummary | null): E2eeBackendConfigInput | null {
  if (!summary) return null
  const keep = { action: 'keep' } as const
  const trustedCertificate = summary.trustedCertificate?.trim().toLowerCase() || null
  if (summary.kind === 'webdav') {
    return {
      kind: 'webdav',
      url: summary.url.trim(),
      remotePath: summary.remotePath.trim(),
      username: summary.username.trim(),
      password: keep,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCertificate,
    }
  }
  if (summary.kind === 's3') {
    return {
      kind: 's3',
      endpoint: summary.endpoint.trim(),
      region: summary.region.trim(),
      bucket: summary.bucket.trim(),
      prefix: summary.prefix.trim(),
      accessKeyId: summary.accessKeyId.trim(),
      secretAccessKey: keep,
      pathStyle: summary.pathStyle,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCertificate,
    }
  }
  if (summary.kind === 'githubGist' || summary.kind === 'gitee') {
    return {
      kind: summary.kind,
      gistId: summary.gistId.trim(),
      filename: summary.filename.trim() || DEFAULT_GIST_FILENAME,
      apiUrl: summary.apiUrl.trim(),
      token: keep,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCertificate,
    }
  }
  return {
    kind: summary.kind,
    serverUrl: summary.serverUrl.trim(),
    repo: summary.repo.trim(),
    filePath: summary.filePath.trim() || DEFAULT_REPO_FILE_PATH,
    token: keep,
    allowInsecureHttp: summary.allowInsecureHttp,
    trustedCertificate,
  }
}
