import { useContext, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { mcpClientGroups, mcpStatusText } from '@/features/mcp/mcp-status-text'
import { useMcpStatus } from '@/features/mcp/use-mcp-status'
import { WebInstanceSecuritySummary, WebRemoteMcpOAuthClients, WebRemoteMcpTokens } from '@/features/web-auth/web-account-security'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { settingsKeys } from '@/lib/query-client'
import { mcpClientSnippet } from '@/features/mcp/client-snippet'
import { errorText } from '@/i18n/errors'
import { SettingsGroup, SettingsPage, SettingsRow } from './settings-layout'
import { useSettings } from './settings-queries'
import { McpAgentSetup } from './mcp-agent-setup'
import { McpFeedback } from './mcp-feedback'

export function McpPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const queryClient = useQueryClient()
  const security = useContext(WebInstanceSecurityContext)
  const remoteDisabled = !supports('nativeMcpAgentSetup') && security?.remoteMcpEnabled !== true
  const settings = useSettings(client)
  const status = useMcpStatus(client)
  const enabled = settings.data?.settings.mcp.enabled ?? false
  const allowTrash = settings.data?.settings.mcp.allowTrash ?? false
  const [confirming, setConfirming] = useState(false)
  const [confirmingTrash, setConfirmingTrash] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [errorAction, setErrorAction] = useState<'mcp' | 'trash'>('mcp')
  const config = useQuery({
    queryKey: ['mcp', 'clientConfig'],
    queryFn: () => client.getMcpClientConfig(),
    enabled: supports('nativeMcpAgentSetup'),
    retry: false,
    staleTime: Infinity,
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
  const copy = async () => {
    try {
      const snippet = mcpClientSnippet(config.data ?? await client.getMcpClientConfig())
      await navigator.clipboard.writeText(snippet)
      toast.success(t('mcpCopied'))
    } catch (cause) {
      toast.error(t('mcpCopyFailed'), { description: errorText(cause) })
    }
  }
  const copyPath = async (label: string, path: string) => {
    try {
      await navigator.clipboard.writeText(path)
      toast.success(t('mcpPathCopied', { label }))
    } catch (cause) {
      toast.error(t('mcpCopyFailed'), { description: errorText(cause) })
    }
  }
  const clients = status?.state === 'running' ? mcpClientGroups(status.clients) : []

  return <SettingsPage>
    <SettingsGroup title={t('mcp')}>
      {(settings.isError || error !== null) && <McpFeedback tone="error">
        <span className="block">{t(settings.isError ? 'readFailed' : errorAction === 'trash' ? 'mcpAllowTrashToggleFailed' : 'mcpToggleFailed')}</span>
        {errorText(settings.error ?? error)}
      </McpFeedback>}
      {security && <WebInstanceSecuritySummary security={security} />}
      {remoteDisabled && <p data-settings-notice="" className="text-sm text-muted-foreground">
        {t('webRemoteMcpDisabledHint')}
      </p>}
      <SettingsRow label={t('mcpEnable')} htmlFor="mcp.enabled">
        <Switch id="mcp.enabled" checked={enabled} disabled={remoteDisabled || !settings.data || pending}
          onCheckedChange={(next) => { if (next) setConfirming(true); else void apply(false) }} />
      </SettingsRow>
      <SettingsRow label={t('mcpAllowTrash')} description={t('mcpAllowTrashHint')} htmlFor="mcp.allowTrash">
        <Switch id="mcp.allowTrash" checked={allowTrash} disabled={(remoteDisabled && !allowTrash) || (!enabled && !allowTrash) || !settings.data || pending}
          onCheckedChange={(next) => { if (next) setConfirmingTrash(true); else void applyAllowTrash(false) }} />
      </SettingsRow>
      {allowTrash && <p data-settings-notice="" role="note" className="text-xs text-amber-700 dark:text-amber-400">
        {t(enabled ? 'mcpAllowTrashEnabledNotice' : 'mcpAllowTrashIdleNotice')}
      </p>}
      <SettingsRow label={t('mcpStatus')}>
        <span role="status" aria-label={t('mcpStatus')} className="text-sm text-muted-foreground">{mcpStatusText(status, enabled)}</span>
      </SettingsRow>
      {clients.length > 0 && <ul data-settings-notice="" aria-label={t('mcpClientsConnected')} className="space-y-0.5 text-xs text-muted-foreground">
        {clients.map((name) => <li key={name}>{name}</li>)}
      </ul>}
      {clients.length > 0 && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('mcpClientLabelsHint')}</p>}
    </SettingsGroup>
    {!supports('nativeMcpAgentSetup') ? (
      security?.remoteMcpEnabled && <div className="flex flex-col gap-3">
        {security.mcpOAuthMode === 'builtin' && <WebRemoteMcpOAuthClients />}
        <WebRemoteMcpTokens />
      </div>
    ) : (
      <>
        {client.mcpPreviewStatus && client.getMcpPreviewConfig && <AssistantPreview
          status={client.mcpPreviewStatus} config={client.getMcpPreviewConfig} />}
        <McpAgentSetup client={client} />
        <SettingsGroup title={t('mcpClients')} description={t('mcpClientsHint')}>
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
          <AlertDialogTitle>{t('mcpConfirmTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p>{t('mcpConfirmAccess')}</p>
            <p>{t('mcpConfirmLimits')}</p>
            <p>{t('mcpConfirmLocal')}</p>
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
            <p>{t('mcpAllowTrashConfirmScope')}</p>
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
  </SettingsPage>
}

function AssistantPreview({ status, config }: {
  status: NonNullable<MailxClient['mcpPreviewStatus']>
  config: NonNullable<MailxClient['getMcpPreviewConfig']>
}) {
  const { t } = useTranslation('settings')
  const [confirming, setConfirming] = useState(false)
  const queryClient = useQueryClient()
  const queryKey = ['mcp', 'assistantPreview']
  const current = useQuery({
    queryKey, queryFn: () => status(), retry: false, refetchOnMount: 'always',
    refetchInterval: (query) => query.state.data?.state === 'running' ? 5000 : false,
  })
  const toggle = useMutation({
    mutationFn: (enabled: boolean) => status(enabled),
    onMutate: () => queryClient.cancelQueries({ queryKey }),
    onSuccess: (result) => queryClient.setQueryData(queryKey, result),
    onError: () => queryClient.invalidateQueries({ queryKey }),
  })
  const clients = current.data?.state === 'running' ? mcpClientGroups(current.data.clients) : []
  const running = current.data?.state === 'running'
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(mcpClientSnippet(await config(), 'mailx-assistant'))
      toast.success(t('mcpCopied'))
    } catch (cause) {
      toast.error(t('mcpCopyFailed'), { description: errorText(cause) })
    }
  }
  return <SettingsGroup title={t('mcpPreviewTitle')} description={t('mcpPreviewHint')}>
    <SettingsRow label={t('mcpPreviewEnable')} htmlFor="mcp.preview">
      <Switch id="mcp.preview" checked={running} disabled={current.isPending || toggle.isPending}
        onCheckedChange={(next) => { if (next) setConfirming(true); else toggle.mutate(false) }} />
    </SettingsRow>
    {(current.error || toggle.error) && <McpFeedback tone="error">{errorText(current.error ?? toggle.error)}</McpFeedback>}
    {current.data && <SettingsRow label={t('mcpPreviewStatus')}>
      <span role="status" aria-label={t('mcpPreviewStatus')} className="text-sm text-muted-foreground">{mcpStatusText(current.data, running)}</span>
    </SettingsRow>}
    {clients.length > 0 && <ul data-settings-notice="" aria-label={t('mcpClientsConnected')} className="space-y-0.5 text-xs text-muted-foreground">
      {clients.map((name) => <li key={name}>{name}</li>)}
    </ul>}
    {clients.length > 0 && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('mcpClientLabelsHint')}</p>}
    {running && <div><Button variant="outline" size="sm" onClick={() => void copy()}>{t('mcpPreviewCopy')}</Button></div>}
    <AlertDialog open={confirming} onOpenChange={setConfirming}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('mcpPreviewConfirm')}</AlertDialogTitle>
          <AlertDialogDescription>{t('mcpPreviewCost')}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('mcpConfirmCancel')}</AlertDialogCancel>
          <AlertDialogAction onClick={() => { setConfirming(false); toggle.mutate(true) }}>{t('mcpConfirmEnable')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  </SettingsGroup>
}
