import { useContext, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button, buttonVariants } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { writeClipboardText } from '@/lib/clipboard'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { loadMailTree } from '@/features/mail/mail-tree'
import { mcpClientGroups, mcpStatusText } from '@/features/mcp/mcp-status-text'
import { useMcpStatus } from '@/features/mcp/use-mcp-status'
import { WebRemoteMcpOAuthClients, WebRemoteMcpTokens } from '@/features/web-auth/web-account-security'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, settingsKeys } from '@/lib/query-client'
import { mcpClientSnippet } from '@/features/mcp/client-snippet'
import { errorText } from '@/i18n/errors'
import { SettingsGroup, SettingsPage, SettingsRow } from './settings-layout'
import { useSettings } from './settings-queries'
import { McpAgentSetup } from './mcp-agent-setup'
import { McpFeedback } from './mcp-feedback'
import { useInstanceSettings } from './instance-settings'

const CONNECTION_LIMIT_PRESETS = [8, 16, 32, 48, 64] as const

export function McpPane({ client, onNavigate }: { client: MailxClient; onNavigate?: (section: 'server') => void }) {
  const { t } = useTranslation('settings')
  const queryClient = useQueryClient()
  const web = useContext(WebSessionContext) !== null
  const instance = useInstanceSettings()
  const security = instance.data
  const remote = security?.remoteMcp
  const primary = web && security?.access.publicOrigin === window.location.origin
  const nativeSetup = !web && supports('nativeMcpAgentSetup')
  const toolsUnavailable = !nativeSetup && !web
  const settings = useSettings(client)
  const status = useMcpStatus(client)
  const enabled = settings.data?.settings.mcp.enabled ?? false
  const allowTrash = settings.data?.settings.mcp.allowTrash ?? false
  const readHtml = settings.data?.settings.mcp.readHtml ?? false
  const maxConnections = settings.data?.settings.mcp.maxConnections ?? 32
  const excludedAccounts = settings.data?.settings.mcp.excludedAccounts ?? []
  const [confirming, setConfirming] = useState(false)
  const [confirmingTrash, setConfirmingTrash] = useState(false)
  const [confirmingReadHtml, setConfirmingReadHtml] = useState(false)
  const [activityOpen, setActivityOpen] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [errorAction, setErrorAction] = useState<'mcp' | 'trash' | 'readHtml' | 'scope' | 'connections'>('mcp')
  const config = useQuery({
    queryKey: ['mcp', 'clientConfig'],
    queryFn: () => client.getMcpClientConfig(),
    enabled: nativeSetup,
    retry: false,
    staleTime: Infinity,
  })
  const accountsQuery = useQuery({
    queryKey: mailKeys.tree(),
    queryFn: () => loadMailTree(client),
    select: (tree) => tree.accounts,
  })
  const accounts = sortAccountsForDisplay(accountsQuery.data ?? [], settings.data?.settings.layout.accountOrder ?? [])
  const activity = useQuery({
    queryKey: ['mcp', 'activity', status?.state, status?.state === 'running' ? status.clients.length : 0],
    queryFn: () => client.getMcpActivity(),
    enabled: activityOpen && !toolsUnavailable,
    retry: false,
  })

  const apply = async (next: boolean) => {
    setConfirming(false)
    setPending(true)
    setError(null)
    setErrorAction('mcp')
    try {
      await client.setMcpEnabled(next)
      await queryClient.invalidateQueries({ queryKey: settingsKeys.all })
    } catch (cause) {
      setError(cause)
    } finally {
      setPending(false)
    }
  }
  const applyAllowTrash = async (next: boolean) => {
    setConfirmingTrash(false)
    setPending(true)
    setError(null)
    setErrorAction('trash')
    try {
      await client.setMcpAllowTrash(next)
      await queryClient.invalidateQueries({ queryKey: settingsKeys.all })
    } catch (cause) {
      setError(cause)
    } finally {
      setPending(false)
    }
  }
  const applyReadHtml = async (next: boolean) => {
    setConfirmingReadHtml(false)
    setPending(true)
    setError(null)
    setErrorAction('readHtml')
    try {
      await client.setMcpReadHtml(next)
      await queryClient.invalidateQueries({ queryKey: settingsKeys.all })
    } catch (cause) {
      setError(cause)
    } finally {
      setPending(false)
    }
  }
  const applyExcludedAccounts = async (nextExcluded: string[]) => {
    setPending(true)
    setError(null)
    setErrorAction('scope')
    try {
      await client.setMcpExcludedAccounts(nextExcluded)
      await queryClient.invalidateQueries({ queryKey: settingsKeys.all })
    } catch (cause) {
      setError(cause)
    } finally {
      setPending(false)
    }
  }
  const applyMaxConnections = async (nextLimit: number) => {
    setPending(true)
    setError(null)
    setErrorAction('connections')
    try {
      await client.setMcpMaxConnections(nextLimit)
      await queryClient.invalidateQueries({ queryKey: settingsKeys.all })
    } catch (cause) {
      setError(cause)
    } finally {
      setPending(false)
    }
  }
  const excludedSet = new Set(excludedAccounts)
  const toggleAccount = (id: string, allowed: boolean) => {
    const next = new Set(excludedSet)
    if (allowed) next.delete(id)
    else next.add(id)
    void applyExcludedAccounts([...next].sort())
  }
  const connectionOptions = [...new Set<number>([...CONNECTION_LIMIT_PRESETS, maxConnections])].sort((a, b) => a - b)
  const connectionItems: Record<string, string> = Object.fromEntries(
    connectionOptions.map((n) => [String(n), String(n)]),
  )
  const copy = async () => {
    try {
      const snippet = mcpClientSnippet(config.data ?? await client.getMcpClientConfig())
      if (await writeClipboardText(snippet)) toast.success(t('mcpCopied'))
      else toast.error(t('mcpCopyFailed'))
    } catch (cause) {
      toast.error(t('mcpCopyFailed'), { description: errorText(cause) })
    }
  }
  const copyPath = async (label: string, path: string) => {
    if (await writeClipboardText(path)) toast.success(t('mcpPathCopied', { label }))
    else toast.error(t('mcpCopyFailed'))
  }
  const clients = status?.state === 'running' ? mcpClientGroups(status.clients) : []

  return <SettingsPage>
    <SettingsGroup title={t('mcp')}>
      {(settings.isError || error !== null) && <McpFeedback tone="error">
        <span className="block">{t(
          settings.isError
            ? 'readFailed'
            : errorAction === 'trash'
              ? 'mcpAllowTrashToggleFailed'
              : errorAction === 'readHtml'
                ? 'mcpReadHtmlToggleFailed'
                : errorAction === 'scope'
                  ? 'mcpAccountsUpdateFailed'
                  : errorAction === 'connections'
                    ? 'mcpMaxConnectionsUpdateFailed'
                    : 'mcpToggleFailed',
        )}</span>
        {errorText(settings.error ?? error)}
      </McpFeedback>}
      {web && instance.isError && (
        <ErrorNotice message={t('webServer.readFailed')} actionLabel={t('retry')}
          onAction={() => void instance.refetch()} actionDisabled={instance.isFetching} />
      )}
      {web && remote && (
        <SettingsRow label={t('webRemoteMcpCapability')}
          description={t(`webMcp.${remote.mode}`)}>
          {onNavigate && <Button size="sm" variant="outline" onClick={() => onNavigate('server')}>{t('webServer.open')}</Button>}
        </SettingsRow>
      )}
      {web && remote?.mode === 'disabled' && <p data-settings-notice="" className="text-sm text-muted-foreground">
        {t('webRemoteMcpDisabledHint')}
      </p>}
      <SettingsRow label={t(web ? 'webMcp.tools' : 'mcpEnable')} htmlFor="mcp.enabled" anchor="mcp.enabled">
        <Switch id="mcp.enabled" checked={enabled} disabled={toolsUnavailable || !settings.data || pending}
          onCheckedChange={(next) => { if (next) setConfirming(true); else void apply(false) }} />
      </SettingsRow>
      <SettingsRow label={t('mcpAllowTrash')} description={t('mcpAllowTrashHint')} htmlFor="mcp.allowTrash" anchor="mcp.allowTrash">
        <Switch id="mcp.allowTrash" checked={allowTrash} disabled={((toolsUnavailable || !enabled) && !allowTrash) || !settings.data || pending}
          onCheckedChange={(next) => { if (next) setConfirmingTrash(true); else void applyAllowTrash(false) }} />
      </SettingsRow>
      {allowTrash && <p data-settings-notice="" role="note" className="text-xs text-amber-700 dark:text-amber-400">
        {t(enabled ? 'mcpAllowTrashEnabledNotice' : 'mcpAllowTrashIdleNotice')}
      </p>}
      <SettingsRow label={t('mcpReadHtml')} description={t('mcpReadHtmlHint')} htmlFor="mcp.readHtml" anchor="mcp.readHtml">
        <Switch id="mcp.readHtml" checked={readHtml} disabled={((toolsUnavailable || !enabled) && !readHtml) || !settings.data || pending}
          onCheckedChange={(next) => { if (next) setConfirmingReadHtml(true); else void applyReadHtml(false) }} />
      </SettingsRow>
      {readHtml && <p data-settings-notice="" role="note" className="text-xs text-amber-700 dark:text-amber-400">
        {t(enabled ? 'mcpReadHtmlEnabledNotice' : 'mcpReadHtmlIdleNotice')}
      </p>}
      <SettingsRow label={t('mcpStatus')}>
        <span role="status" aria-label={t('mcpStatus')} className="text-sm text-muted-foreground">
          {web && remote?.mode === 'disabled' ? t('mcpStatusOff') : mcpStatusText(status, enabled)}
        </span>
      </SettingsRow>
      {clients.length > 0 && <ul data-settings-notice="" aria-label={t('mcpClientsConnected')} className="space-y-0.5 text-xs text-muted-foreground">
        {clients.map((name) => <li key={name}>{name}</li>)}
      </ul>}
      {clients.length > 0 && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('mcpClientLabelsHint')}</p>}
      {accounts.length > 0 && (
        <SettingsRow label={t('mcpAccounts')} description={t('mcpAccountsDescription')} stack anchor="mcp.accounts">
          <div role="group" aria-label={t('mcpAccounts')} className="flex w-full min-w-0 flex-col items-start gap-2">
            {accounts.map((account) => {
              const label = account.authentication.kind === 'local' ? t('localFolders') : account.displayName
              return (
                <label key={account.id} className="flex max-w-full min-w-0 items-center gap-2 text-sm">
                  <Checkbox
                    checked={!excludedSet.has(account.id)}
                    disabled={toolsUnavailable || !settings.data || pending}
                    aria-label={label}
                    onCheckedChange={(allowed) => toggleAccount(account.id, allowed === true)}
                  />
                  <AccountAvatar
                    accountId={account.id}
                    displayName={label}
                    color={account.color}
                    providerId={account.providerId}
                    useProviderIcon={account.useProviderIcon}
                    icon={account.icon}
                    className="size-5 shrink-0 text-[10px]"
                  />
                  <span className="truncate">{label}</span>
                </label>
              )
            })}
          </div>
        </SettingsRow>
      )}
      {nativeSetup && (
        <SettingsRow
          label={t('mcpMaxConnections')}
          description={t('mcpMaxConnectionsHint')}
          htmlFor="mcp.maxConnections"
          anchor="mcp.maxConnections"
        >
          <Select
            value={String(maxConnections)}
            items={connectionItems}
            disabled={toolsUnavailable || !settings.data || pending}
            onValueChange={(value: string | null) => {
              if (!value) return
              const parsed = Number(value)
              if (Number.isInteger(parsed) && parsed !== maxConnections) {
                void applyMaxConnections(parsed)
              }
            }}
          >
            <SelectTrigger id="mcp.maxConnections" className="w-24">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {connectionOptions.map((n) => (
                <SelectItem key={n} value={String(n)}>{String(n)}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
      )}
      {!toolsUnavailable && (
        <Collapsible open={activityOpen} onOpenChange={setActivityOpen}>
          <div className="flex items-center justify-between gap-2">
            <CollapsibleTrigger className="text-xs text-muted-foreground hover:text-foreground">
              {t('mcpActivityTitle')}
            </CollapsibleTrigger>
            {activityOpen && (
              <Button variant="ghost" size="sm" disabled={activity.isFetching} onClick={() => void activity.refetch()}>
                {t('mcpActivityRefresh')}
              </Button>
            )}
          </div>
          <CollapsibleContent className="mt-2 flex flex-col gap-2">
            <p className="text-xs text-muted-foreground">{t('mcpActivityPrivacyNote')}</p>
            {activity.isError ? (
              <McpFeedback tone="error">{errorText(activity.error)}</McpFeedback>
            ) : (activity.data?.length ?? 0) === 0 ? (
              <p className="text-xs text-muted-foreground">{t('mcpActivityEmpty')}</p>
            ) : (
              <ul aria-label={t('mcpActivityTitle')} className="max-h-48 space-y-1 overflow-y-auto text-xs">
                {activity.data!.map((entry, idx) => (
                  <li key={`${entry.timestamp}-${entry.toolId}-${idx}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 font-mono">
                    <span className="truncate">
                      {entry.clientLabel ?? t('mcpClientUnknown')} · {entry.toolId}
                    </span>
                    <span className="shrink-0 text-muted-foreground">
                      {entry.ok ? t('mcpActivityOk') : (entry.errorCode ?? t('mcpActivityError'))}
                      {' · '}
                      {t('mcpActivityResources', { count: entry.resourceCount })}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </CollapsibleContent>
        </Collapsible>
      )}
    </SettingsGroup>
    {!nativeSetup ? (
      security && remote && <div key={security.access.publicOrigin} className="flex min-w-0 flex-col gap-3">
        {remote.mode !== 'disabled' && !primary && <div className="flex flex-wrap items-center gap-2 text-xs">
          <span>{t('webMcp.needPrimary')}</span>
          <a href={security.access.publicOrigin + '/'} target="_blank" rel="noopener noreferrer" className={buttonVariants({ variant: 'outline', size: 'sm' })}>
            {t('webOidc.goPrimary')}
          </a>
        </div>}
        {remote.mode === 'builtin' && <WebRemoteMcpOAuthClients key={remote.dcrAllowedHosts?.join(',')}
          endpoint={security.access.publicOrigin + '/mcp'} dcrEnabled={remote.dcrAllowedHosts !== null} canIssue={primary} />}
        <WebRemoteMcpTokens key={remote.mode} endpoint={remote.mode === 'disabled' ? null : security.access.publicOrigin + '/mcp'}
          canIssue={primary && remote.mode !== 'disabled'} />
      </div>
    ) : (
      <>
        <McpAgentSetup client={client} />
        <SettingsGroup title={t('mcpClients')} description={t('mcpClientsHint')} anchor="mcp.clients">
          <div>
            <Button variant="outline" size="sm" disabled={config.isError} onClick={() => void copy()}>{t('mcpCopyConfig')}</Button>
          </div>
          {config.isError
            ? <McpFeedback tone="error">{errorText(config.error)}</McpFeedback>
            : <Collapsible>
              <CollapsibleTrigger className="text-xs text-muted-foreground hover:text-foreground">{t('mcpManualSetup')}</CollapsibleTrigger>
              <CollapsibleContent className="mt-2 flex flex-col gap-2">
                {config.data && ([
                  { id: 'command', label: t('mcpCommandPath'), shown: config.data.display.command, full: config.data.command },
                  { id: 'discovery', label: t('mcpDiscoveryPath'), shown: config.data.display.discovery, full: config.data.args[1] ?? '' },
                ] as const).map((item) => <div key={item.id} className="flex items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-col gap-1">
                    <span className="text-xs text-muted-foreground">{item.label}</span>
                    <code className="break-all font-mono text-xs select-text" data-testid={`mcp-${item.id}-path`}>{item.shown}</code>
                  </div>
                  <Button variant="outline" size="sm" aria-label={t('mcpCopyPath', { label: item.label })} onClick={() => void copyPath(item.label, item.full)}>{t('mcpCopyShort')}</Button>
                </div>)}
              </CollapsibleContent>
            </Collapsible>}
        </SettingsGroup>
      </>
    )}
    <AlertDialog open={confirming} onOpenChange={setConfirming}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t(web ? 'webMcp.confirmTools' : 'mcpConfirmTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p>{t('mcpConfirmAccess')}</p>
            <p>{t(web ? 'webMcp.toolLimits' : 'mcpConfirmLimits')}</p>
            {!web && <p>{t('mcpConfirmLocal')}</p>}
            <p>{t('mcpConfirmOff')}</p>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('mcpConfirmCancel')}</AlertDialogCancel>
          <AlertDialogAction onClick={() => void apply(true)}>{t('mcpConfirmEnable')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
    <AlertDialog open={confirmingTrash} onOpenChange={setConfirmingTrash}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('mcpAllowTrashConfirmTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p>{t(web ? 'webMcp.trashScope' : 'mcpAllowTrashConfirmScope')}</p>
            <p>{t('mcpAllowTrashConfirmLimits')}</p>
            <p>{t('mcpAllowTrashConfirmOff')}</p>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('mcpConfirmCancel')}</AlertDialogCancel>
          <AlertDialogAction onClick={() => void applyAllowTrash(true)}>{t('mcpAllowTrashConfirmEnable')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
    <AlertDialog open={confirmingReadHtml} onOpenChange={setConfirmingReadHtml}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('mcpReadHtmlConfirmTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p>{t(web ? 'webMcp.readHtmlScope' : 'mcpReadHtmlConfirmScope')}</p>
            <p>{t('mcpReadHtmlConfirmLimits')}</p>
            <p>{t('mcpReadHtmlConfirmOff')}</p>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('mcpConfirmCancel')}</AlertDialogCancel>
          <AlertDialogAction onClick={() => void applyReadHtml(true)}>{t('mcpReadHtmlConfirmEnable')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  </SettingsPage>
}
