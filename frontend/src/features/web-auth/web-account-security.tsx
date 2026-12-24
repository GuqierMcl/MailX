import { useCallback, useContext, useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  AtSignIcon,
  Logout03Icon,
  MoreHorizontalIcon,
  Settings01Icon,
  Shield01Icon,
} from '@hugeicons/core-free-icons'
import { Badge } from '@/components/ui/badge'
import { writeClipboardText } from '@/lib/clipboard'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Input } from '@/components/ui/input'
import { SidebarMenuButton, SidebarMenuItem } from '@/components/ui/sidebar'
import { toast } from '@/components/ui/toast'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { SettingsGroup, SettingsPage, SettingsRow } from '@/features/settings/settings-layout'
import type { SettingsSection } from '@/features/settings/settings-dialog'
import { WebInstanceSecurityContext, WebUserSessionContext } from './web-instance-security-context'
import { InsecureConnectionNotice } from './insecure-connection-notice'
import {
  createMcpOAuthClient,
  createMcpToken,
  fetchTotpStatus,
  listMcpOAuthClients,
  listMcpTokens,
  logoutWebSession,
  notifyWebSessionExpired,
  regenerateTotpRecoveryCodes,
  revokeMcpOAuthClient,
  revokeMcpToken,
  WebAuthApiError,
  type CreatedMcpOAuthClient,
  type CreatedMcpToken,
  type McpOAuthClientsListResponse,
  type McpTokensListResponse,
  type TotpStatusResponse,
  type WebAuthUser,
  type WebInstanceSecurity,
} from './auth-api'

async function copyTextWithToast(
  value: string,
  successMessage: string,
  errorMessage: string,
): Promise<void> {
  try {
    if (await writeClipboardText(value)) toast.success(successMessage)
    else toast.error(errorMessage)
  } catch {
    toast.error(errorMessage)
  }
}

export function WebRemoteMcpOAuthClients() {
  const { t } = useTranslation('settings')
  const [data, setData] = useState<McpOAuthClientsListResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [clientName, setClientName] = useState('')
  const [redirectInput, setRedirectInput] = useState('')
  const [creating, setCreating] = useState(false)
  const [createdOnce, setCreatedOnce] = useState<CreatedMcpOAuthClient | null>(null)
  const [revokingId, setRevokingId] = useState<string | null>(null)

  const reload = useCallback(async () => {
    try {
      const res = await listMcpOAuthClients()
      setData(res)
    } catch (err) {
      if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
        notifyWebSessionExpired()
      }
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    let active = true
    void listMcpOAuthClients()
      .then((res) => {
        if (active) setData(res)
      })
      .catch((err) => {
        if (!active) return
        if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
          notifyWebSessionExpired()
        }
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [])

  const parsedRedirects = redirectInput
    .split(/[\s,]+/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0)

  const handleCreate = async (event: React.FormEvent) => {
    event.preventDefault()
    const cleanName = clientName.trim()
    if (!cleanName || parsedRedirects.length === 0) {
      toast.error(t('webMcpOAuthNeedRedirect'))
      return
    }
    setCreating(true)
    try {
      const created = await createMcpOAuthClient({
        name: cleanName,
        redirectUris: parsedRedirects,
      })
      setCreatedOnce(created)
      setClientName('')
      setRedirectInput('')
      toast.success(t('webMcpOAuthCreatedToast'))
      await reload()
    } catch (err) {
      if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
        notifyWebSessionExpired()
        return
      }
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setCreating(false)
    }
  }

  const handleRevoke = async (clientId: string) => {
    setRevokingId(clientId)
    try {
      await revokeMcpOAuthClient(clientId)
      if (createdOnce?.clientId === clientId) {
        setCreatedOnce(null)
      }
      toast.success(t('webMcpOAuthRevokedToast'))
      await reload()
    } catch (err) {
      if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
        notifyWebSessionExpired()
        return
      }
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setRevokingId(null)
    }
  }

  const endpoint = data?.endpoint ?? `${window.location.origin}/mcp`
  const clients = data?.clients ?? []

  return (
    <div className="flex flex-col gap-3 rounded-lg border border-border/70 bg-card/50 p-4">
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-sm font-medium">{t('webMcpOAuthSectionTitle')}</span>
          <Badge variant="outline">
            {data?.dcrEnabled === true
              ? t('webMcpOAuthDiscoveryHint')
              : t('webMcpOAuthDiscoveryOnlyHint')}
          </Badge>
        </div>
        <span className="text-xs text-muted-foreground">{t('webMcpOAuthSectionHint')}</span>
      </div>

      <div className="flex flex-col gap-1">
        <span className="text-xs text-muted-foreground">{t('webMcpOAuthEndpointLabel')}</span>
        <div className="flex items-center gap-2">
          <code className="min-w-0 flex-1 truncate rounded bg-muted px-2 py-1 font-mono text-xs select-all">
            {endpoint}
          </code>
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() =>
              void copyTextWithToast(endpoint, t('mcpCopied'), t('mcpCopyFailed'))
            }
          >
            {t('mcpCopyShort')}
          </Button>
        </div>
      </div>

      <form onSubmit={(e) => void handleCreate(e)} className="flex flex-col gap-2 pt-1">
        <div className="grid gap-2 sm:grid-cols-2">
          <Input
            value={clientName}
            onChange={(e) => setClientName(e.target.value)}
            placeholder={t('webMcpOAuthNamePlaceholder')}
            className="h-8 text-xs"
            disabled={creating}
          />
          <Input
            value={redirectInput}
            onChange={(e) => setRedirectInput(e.target.value)}
            placeholder={t('webMcpOAuthRedirectPlaceholder')}
            className="h-8 font-mono text-xs"
            disabled={creating}
          />
        </div>
        <div className="flex justify-end">
          <Button
            type="submit"
            size="sm"
            variant="outline"
            disabled={creating || !clientName.trim() || parsedRedirects.length === 0}
          >
            {t('webMcpOAuthCreateButton')}
          </Button>
        </div>
      </form>

      {createdOnce && (
        <div className="flex flex-col gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-xs">
          <span className="font-medium text-amber-900 dark:text-amber-200">
            {t('webMcpOAuthOnceNotice')}
          </span>
          <div className="flex flex-col gap-1">
            <span className="text-muted-foreground">{t('webMcpOAuthClientIdLabel')}</span>
            <div className="flex items-center gap-2">
              <code className="min-w-0 flex-1 break-all rounded bg-background px-2 py-1 font-mono text-[11px] select-all">
                {createdOnce.clientId}
              </code>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() =>
                  void copyTextWithToast(
                    createdOnce.clientId,
                    t('mcpCopied'),
                    t('mcpCopyFailed'),
                  )
                }
              >
                {t('mcpCopyShort')}
              </Button>
            </div>
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-muted-foreground">{t('webMcpOAuthClientSecretLabel')}</span>
            <div className="flex items-center gap-2">
              <code className="min-w-0 flex-1 break-all rounded bg-background px-2 py-1 font-mono text-[11px] select-all">
                {createdOnce.clientSecret}
              </code>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() =>
                  void copyTextWithToast(
                    createdOnce.clientSecret,
                    t('mcpCopied'),
                    t('mcpCopyFailed'),
                  )
                }
              >
                {t('mcpCopyShort')}
              </Button>
            </div>
          </div>
        </div>
      )}

      {loading ? (
        <span className="text-xs text-muted-foreground">{t('mcpAgentsLoading')}</span>
      ) : clients.length === 0 ? (
        <span className="text-xs text-muted-foreground">{t('webMcpOAuthEmpty')}</span>
      ) : (
        <ul className="divide-y divide-border/60 rounded-md border border-border/60">
          {clients.map((item) => (
            <li
              key={item.clientId}
              className="flex items-center justify-between gap-2 px-3 py-2 text-xs"
            >
              <div className="flex min-w-0 flex-col gap-0.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="truncate font-medium">{item.name}</span>
                  <Badge variant="secondary">
                    {item.registrationSource === 'dcr'
                      ? t('webMcpOAuthSourceDcr')
                      : t('webMcpOAuthSourceManual')}
                  </Badge>
                  {item.activeTokenCount > 0 && (
                    <Badge variant="outline">
                      {t('webMcpOAuthActiveTokens', { count: item.activeTokenCount })}
                    </Badge>
                  )}
                </div>
                <span className="truncate font-mono text-[11px] text-muted-foreground">
                  {item.clientId} · {item.redirectUris.join(', ')}
                </span>
                <span className="text-[11px] text-muted-foreground">
                  {item.lastUsedAt
                    ? t('webMcpOAuthLastUsed', {
                        time: new Date(item.lastUsedAt * 1000).toLocaleString(),
                      })
                    : t('webMcpOAuthNeverUsed')}
                </span>
              </div>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                disabled={revokingId === item.clientId}
                onClick={() => void handleRevoke(item.clientId)}
              >
                {t('webMcpOAuthRevoke')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

export function WebRemoteMcpTokens() {
  const { t } = useTranslation('settings')
  const [data, setData] = useState<McpTokensListResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [tokenName, setTokenName] = useState('')
  const [creating, setCreating] = useState(false)
  const [createdOnce, setCreatedOnce] = useState<CreatedMcpToken | null>(null)
  const [revokingId, setRevokingId] = useState<string | null>(null)

  const reload = useCallback(async () => {
    try {
      const res = await listMcpTokens()
      setData(res)
    } catch (err) {
      // An expired session must reach the login screen, not read as "no tokens".
      if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
        notifyWebSessionExpired()
      }
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    let active = true
    void listMcpTokens()
      .then((res) => {
        if (active) setData(res)
      })
      .catch((err: unknown) => {
        if (err instanceof WebAuthApiError && err.code === 'unauthenticated') {
          notifyWebSessionExpired()
        }
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [])

  const handleCreate = async () => {
    const trimmed = tokenName.trim()
    if (!trimmed || creating) return
    setCreating(true)
    try {
      const created = await createMcpToken({ name: trimmed, ttlDays: 90 })
      setCreatedOnce(created)
      setTokenName('')
      await reload()
      toast.success(t('webMcpTokenCreated'))
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setCreating(false)
    }
  }

  const handleRevoke = async (id: string) => {
    if (revokingId) return
    setRevokingId(id)
    try {
      await revokeMcpToken(id)
      if (createdOnce?.item.id === id) {
        setCreatedOnce(null)
      }
      await reload()
      toast.success(t('webMcpTokenRevoked'))
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setRevokingId(null)
    }
  }

  const copyText = async (value: string) =>
    copyTextWithToast(value, t('mcpCopied'), t('mcpCopyFailed'))

  const endpoint = data?.endpoint ?? `${window.location.origin}/mcp`
  const activeTokens = (data?.tokens ?? []).filter((item) => item.revokedAt === null)

  return (
    <div className="flex flex-col gap-3 rounded-lg border border-border/70 bg-card/50 p-4">
      <div className="flex flex-col gap-1">
        <span className="text-sm font-medium">{t('webMcpTokensTitle')}</span>
        <span className="text-xs text-muted-foreground">{t('webMcpTokensHint')}</span>
        <code className="mt-1 rounded bg-muted px-2 py-1 font-mono text-xs select-all">{endpoint}</code>
      </div>

      <div className="flex items-center gap-2">
        <Input
          value={tokenName}
          onChange={(e) => setTokenName(e.target.value)}
          placeholder={t('webMcpTokenNamePlaceholder')}
          className="h-8 flex-1 text-xs"
          maxLength={64}
        />
        <Button
          size="sm"
          disabled={!tokenName.trim() || creating}
          onClick={() => void handleCreate()}
        >
          {creating ? t('mcpAgentWorking') : t('webMcpTokenCreate')}
        </Button>
      </div>

      {createdOnce && (
        <div className="flex flex-col gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-xs">
          <span className="font-medium text-foreground">{t('webMcpTokenOnceNotice')}</span>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded bg-background px-2 py-1 font-mono select-all">
              {createdOnce.token}
            </code>
            <Button
              size="sm"
              variant="outline"
              onClick={() => void copyText(createdOnce.token)}
            >
              {t('mcpCopyShort')}
            </Button>
          </div>
          <div className="flex items-center justify-between gap-2 pt-1">
            <span className="text-muted-foreground">{t('webMcpConfigSnippetLabel')}</span>
            <Button
              size="sm"
              variant="outline"
              onClick={() =>
                void copyText(
                  JSON.stringify(
                    {
                      mcpServers: {
                        mailx: {
                          type: 'streamable-http',
                          url: endpoint,
                          headers: {
                            Authorization: `Bearer ${createdOnce.token}`,
                          },
                        },
                      },
                    },
                    null,
                    2,
                  ),
                )
              }
            >
              {t('mcpCopyConfig')}
            </Button>
          </div>
        </div>
      )}

      {loading ? (
        <span className="text-xs text-muted-foreground">{t('mcpAgentsLoading')}</span>
      ) : activeTokens.length === 0 ? (
        <span className="text-xs text-muted-foreground">{t('webMcpTokenEmpty')}</span>
      ) : (
        <ul className="divide-y divide-border/60 rounded-md border border-border/60">
          {activeTokens.map((tok) => (
            <li key={tok.id} className="flex items-center justify-between gap-2 px-3 py-2 text-xs">
              <div className="flex min-w-0 flex-col">
                <span className="truncate font-medium">{tok.name}</span>
                <span className="font-mono text-muted-foreground">{tok.tokenPrefix}…</span>
              </div>
              <Button
                size="sm"
                variant="ghost"
                className="text-destructive hover:text-destructive"
                disabled={revokingId === tok.id}
                onClick={() => void handleRevoke(tok.id)}
              >
                {t('webMcpTokenRevoke')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

export function WebInstanceSecuritySummary({ security }: { security: WebInstanceSecurity }) {
  const { t } = useTranslation('settings')
  const state = (enabled: boolean) => t(enabled ? 'webCapabilityEnabled' : 'webCapabilityDisabled')
  const rows = [
    [t('webRemoteMcpCapability'), state(security.remoteMcpEnabled)],
    [t('webMcpOAuthCapability'), security.mcpOAuthMode === 'builtin'
      ? t('webMcpOAuthBuiltinMode')
      : security.mcpOAuthMode === 'external_oidc'
        ? t('webMcpOAuthExternalMode')
        : state(false)],
    [t('webMcpDcrCapability'), state(security.mcpOAuthDcrEnabled)],
    [t('webMcpDcrHosts'), security.mcpOAuthDcrAllowedHosts?.join(', ') || t('webNoAllowedHosts')],
    [t('webPrivateOutboundCapability'), state(security.allowPrivateOutbound)],
    [t('webPrivateOutboundHosts'), security.allowedPrivateHosts?.join(', ') || t('webNoAllowedHosts')],
    [t('webCustomProxiesCapability'), state(security.allowCustomProxies)],
  ]

  return (
    <section aria-label={t('webInstanceSecurityTitle')} className="space-y-2 text-sm">
      <h3 className="font-medium">{t('webInstanceSecurityTitle')}</h3>
      <dl className="space-y-1">
        {rows.map(([label, value]) => (
          <div key={label} className="grid grid-cols-2 gap-3">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="break-words">{value}</dd>
          </div>
        ))}
      </dl>
    </section>
  )
}

function formatWebProviderLabel(provider: string, oidcProviderName?: string | null): string {
  return provider === 'oidc' ? (oidcProviderName?.trim() || 'OIDC') : provider.toUpperCase()
}

function formatWebRoleLabel(role: string, t: (key: 'webRoleAdmin' | 'webRoleMember') => string): string {
  return role === 'admin' ? t('webRoleAdmin') : t('webRoleMember')
}

export function WebSidebarUserMenu({
  variant,
  onOpenWebAccount,
  onOpenMailAccounts,
  onOpenSettings,
}: {
  variant: 'sidebar' | 'rail'
  onOpenWebAccount?: () => void
  onOpenMailAccounts: () => void
  onOpenSettings: () => void
}) {
  const { t } = useTranslation('settings')
  const session = useContext(WebUserSessionContext)
  const [busy, setBusy] = useState(false)

  if (!session) return null

  const { user, oidcProviderName, onLoggedOut } = session
  const displayName = user.displayName || user.email
  const initial = displayName.slice(0, 1).toUpperCase()
  const providerLabel = formatWebProviderLabel(user.provider, oidcProviderName)
  const roleLabel = formatWebRoleLabel(user.role, t)

  const handleLogout = async () => {
    if (busy) return
    setBusy(true)
    try {
      await logoutWebSession()
      onLoggedOut()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  const menuContent = (
    <DropdownMenuContent
      side={variant === 'rail' ? 'right' : 'top'}
      align={variant === 'rail' ? 'end' : 'start'}
      className="w-60"
    >
      <div className="flex flex-col gap-1 px-2.5 py-2">
        <div className="flex items-center justify-between gap-2">
          <span className="truncate text-xs font-medium text-foreground">{displayName}</span>
          <Badge variant="secondary" className="shrink-0 text-[10px] font-normal">
            {providerLabel} · {roleLabel}
          </Badge>
        </div>
        <span className="truncate text-[11px] text-muted-foreground select-text">{user.email}</span>
      </div>
      <DropdownMenuSeparator />
      {onOpenWebAccount && (
        <DropdownMenuItem onClick={onOpenWebAccount}>
          <HugeiconsIcon icon={Shield01Icon} />
          <span>{t('webAccountNav')}</span>
        </DropdownMenuItem>
      )}
      <DropdownMenuItem onClick={onOpenMailAccounts}>
        <HugeiconsIcon icon={AtSignIcon} />
        <span>{t('webMenuMailAccounts')}</span>
      </DropdownMenuItem>
      <DropdownMenuItem onClick={onOpenSettings}>
        <HugeiconsIcon icon={Settings01Icon} />
        <span>{t('title')}</span>
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem
        variant="destructive"
        disabled={busy}
        onClick={() => void handleLogout()}
      >
        <HugeiconsIcon icon={Logout03Icon} />
        <span>{t('webSignOut')}</span>
      </DropdownMenuItem>
    </DropdownMenuContent>
  )

  if (variant === 'rail') {
    return (
      <div data-slot="web-sidebar-user">
        <DropdownMenu>
          <Tooltip>
            <TooltipTrigger
              render={
                <DropdownMenuTrigger
                  render={
                    <button
                      type="button"
                      aria-label={t('webAccountMenuAria', { name: displayName })}
                      className="relative inline-flex size-8 items-center justify-center rounded-lg text-sidebar-foreground/75 transition-colors hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-sidebar-ring"
                    />
                  }
                />
              }
            >
              <span className="inline-flex size-6 items-center justify-center rounded-full bg-primary/15 text-[11px] font-semibold text-primary">
                {initial}
              </span>
            </TooltipTrigger>
            <TooltipContent side="right">
              {displayName} ({user.email})
            </TooltipContent>
          </Tooltip>
          {menuContent}
        </DropdownMenu>
      </div>
    )
  }

  return (
    <SidebarMenuItem data-slot="web-sidebar-user" className="mt-1">
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <SidebarMenuButton
              size="lg"
              aria-label={t('webAccountMenuAria', { name: displayName })}
              className="h-11 gap-2.5 rounded-lg px-2"
            />
          }
        >
          <span className="inline-flex size-7 shrink-0 items-center justify-center rounded-full bg-primary/15 text-xs font-semibold text-primary">
            {initial}
          </span>
          <span className="flex min-w-0 flex-1 flex-col text-left leading-tight">
            <span className="truncate text-xs font-medium text-sidebar-foreground">{displayName}</span>
            <span className="truncate text-[11px] text-muted-foreground">{user.email}</span>
          </span>
          <HugeiconsIcon icon={MoreHorizontalIcon} className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        </DropdownMenuTrigger>
        {menuContent}
      </DropdownMenu>
    </SidebarMenuItem>
  )
}

export function WebAccountPane({ onNavigate }: { onNavigate?: (section: SettingsSection) => void }) {
  const { t } = useTranslation('settings')
  const session = useContext(WebUserSessionContext)
  const security = useContext(WebInstanceSecurityContext)
  const [totpStatus, setTotpStatus] = useState<TotpStatusResponse | null>(null)
  const [newCodes, setNewCodes] = useState<string[] | null>(null)
  const [busy, setBusy] = useState(false)

  const totpEnabled = session?.user.totpEnabled ?? false
  useEffect(() => {
    if (!totpEnabled) return
    let active = true
    void fetchTotpStatus()
      .then((res) => {
        if (active) setTotpStatus(res)
      })
      .catch(() => undefined)
    return () => {
      active = false
    }
  }, [totpEnabled])

  if (!session) return null

  const { user, oidcProviderName, onLoggedOut } = session
  const displayName = user.displayName || user.email
  const providerLabel = formatWebProviderLabel(user.provider, oidcProviderName)
  const roleLabel = formatWebRoleLabel(user.role, t)

  const handleLogout = async () => {
    if (busy) return
    setBusy(true)
    try {
      await logoutWebSession()
      onLoggedOut()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  const handleRegenerateCodes = async () => {
    if (busy) return
    setBusy(true)
    try {
      const codes = await regenerateTotpRecoveryCodes()
      setNewCodes(codes)
      setTotpStatus({ totpEnabled: true, remainingRecoveryCodes: codes.length })
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  const stateLabel = (enabled: boolean) => t(enabled ? 'webCapabilityEnabled' : 'webCapabilityDisabled')
  const oauthModeLabel =
    security?.mcpOAuthMode === 'builtin'
      ? t('webMcpOAuthBuiltinMode')
      : security?.mcpOAuthMode === 'external_oidc'
        ? t('webMcpOAuthExternalMode')
        : stateLabel(false)

  return (
    <SettingsPage>
      <InsecureConnectionNotice />

      <SettingsGroup title={t('webAccountIdentityGroup')}>
        <SettingsRow
          label={
            <span className="flex items-center gap-2">
              <span>{displayName}</span>
              <Badge variant="secondary" className="text-[11px] font-normal">
                {providerLabel} · {roleLabel}
              </Badge>
            </span>
          }
          description={<span className="select-text">{user.email}</span>}
        >
          <Button variant="outline" size="sm" disabled={busy} onClick={() => void handleLogout()}>
            {t('webSignOut')}
          </Button>
        </SettingsRow>
      </SettingsGroup>

      {user.totpEnabled && (
        <SettingsGroup title={t('webTotpSectionTitle')}>
          <SettingsRow
            label={t('webTotpSectionTitle')}
            description={
              totpStatus
                ? t('webTotpRemainingCodes', { count: totpStatus.remainingRecoveryCodes })
                : undefined
            }
          >
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => void handleRegenerateCodes()}
            >
              {t('webTotpRegenerate')}
            </Button>
          </SettingsRow>
          {newCodes && (
            <div className="py-3">
              <div className="grid grid-cols-2 gap-1.5 rounded-lg bg-muted p-3 font-mono text-xs select-all">
                {newCodes.map((code) => (
                  <span key={code}>{code}</span>
                ))}
              </div>
            </div>
          )}
        </SettingsGroup>
      )}

      {security && (
        <SettingsGroup title={t('webInstanceSecurityTitle')}>
          <SettingsRow label={t('webRemoteMcpCapability')}>
            <div className="flex items-center gap-2">
              <span className="text-xs text-muted-foreground">{stateLabel(security.remoteMcpEnabled)}</span>
              {security.remoteMcpEnabled && onNavigate && (
                <Button variant="outline" size="sm" onClick={() => onNavigate('mcp')}>
                  {t('webManageRemoteMcp')}
                </Button>
              )}
            </div>
          </SettingsRow>
          <SettingsRow label={t('webMcpOAuthCapability')}>
            <span className="text-xs text-muted-foreground">{oauthModeLabel}</span>
          </SettingsRow>
          <SettingsRow
            label={t('webMcpDcrCapability')}
            description={
              security.mcpOAuthDcrAllowedHosts?.length
                ? security.mcpOAuthDcrAllowedHosts.join(', ')
                : undefined
            }
          >
            <span className="text-xs text-muted-foreground">{stateLabel(security.mcpOAuthDcrEnabled)}</span>
          </SettingsRow>
          <SettingsRow
            label={t('webPrivateOutboundCapability')}
            description={
              security.allowedPrivateHosts?.length
                ? security.allowedPrivateHosts.join(', ')
                : undefined
            }
          >
            <span className="text-xs text-muted-foreground">{stateLabel(security.allowPrivateOutbound)}</span>
          </SettingsRow>
          <SettingsRow label={t('webCustomProxiesCapability')}>
            <span className="text-xs text-muted-foreground">{stateLabel(security.allowCustomProxies)}</span>
          </SettingsRow>
        </SettingsGroup>
      )}
    </SettingsPage>
  )
}

export function WebAccountButton({
  user,
  oidcProviderName,
  onLoggedOut,
}: {
  user: WebAuthUser
  oidcProviderName?: string | null
  onLoggedOut: () => void
}) {
  const { t } = useTranslation('settings')
  const security = useContext(WebInstanceSecurityContext)
  const [open, setOpen] = useState(false)
  const [totpStatus, setTotpStatus] = useState<TotpStatusResponse | null>(null)
  const [newCodes, setNewCodes] = useState<string[] | null>(null)
  const [busy, setBusy] = useState(false)
  const providerLabel = user.provider === 'oidc'
    ? (oidcProviderName?.trim() || 'OIDC')
    : user.provider.toUpperCase()

  useEffect(() => {
    if (!open || !user.totpEnabled) return
    void fetchTotpStatus()
      .then(setTotpStatus)
      .catch(() => undefined)
  }, [open, user.totpEnabled])

  const handleLogout = async () => {
    if (busy) return
    setBusy(true)
    try {
      await logoutWebSession()
      setOpen(false)
      onLoggedOut()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  const handleRegenerateCodes = async () => {
    if (busy) return
    setBusy(true)
    try {
      const codes = await regenerateTotpRecoveryCodes()
      setNewCodes(codes)
      setTotpStatus({ totpEnabled: true, remainingRecoveryCodes: codes.length })
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        data-window-no-drag=""
        className="h-7 max-w-44 gap-1.5 px-2 text-xs"
        onClick={() => setOpen(true)}
      >
        <span className="inline-flex size-4 shrink-0 items-center justify-center rounded-full bg-primary/15 text-[10px] font-semibold text-primary">
          {(user.displayName || user.email).slice(0, 1).toUpperCase()}
        </span>
        <span className="truncate">{user.displayName || user.email}</span>
      </Button>

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="flex max-h-[min(640px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden p-0 sm:max-w-lg">
          <DialogHeader className="shrink-0 px-4 pt-4 pb-2 pr-10">
            <DialogTitle>{t('webAccountTitle')}</DialogTitle>
            <DialogDescription>{user.email}</DialogDescription>
          </DialogHeader>

          <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pt-2 pb-4">
            <InsecureConnectionNotice />
            <div className="flex items-center justify-between rounded-lg border border-border/70 p-3 text-xs">
              <div className="flex flex-col gap-0.5">
                <span className="font-medium">{user.displayName}</span>
                <span className="text-muted-foreground">
                  {providerLabel} · {user.role}
                </span>
              </div>
              <Button variant="outline" size="sm" disabled={busy} onClick={() => void handleLogout()}>
                {t('webSignOut')}
              </Button>
            </div>

            {user.totpEnabled && (
              <div className="flex flex-col gap-2 rounded-lg border border-border/70 p-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex flex-col">
                    <span className="font-medium">{t('webTotpSectionTitle')}</span>
                    {totpStatus && (
                      <span className="text-muted-foreground">
                        {t('webTotpRemainingCodes', { count: totpStatus.remainingRecoveryCodes })}
                      </span>
                    )}
                  </div>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => void handleRegenerateCodes()}
                  >
                    {t('webTotpRegenerate')}
                  </Button>
                </div>
                {newCodes && (
                  <div className="mt-2 grid grid-cols-2 gap-1.5 rounded bg-muted p-2.5 font-mono text-xs select-all">
                    {newCodes.map((code) => (
                      <span key={code}>{code}</span>
                    ))}
                  </div>
                )}
              </div>
            )}

            {security && <WebInstanceSecuritySummary security={security} />}
            {security?.remoteMcpEnabled && <WebRemoteMcpTokens />}
          </div>
        </DialogContent>
      </Dialog>
    </>
  )
}
