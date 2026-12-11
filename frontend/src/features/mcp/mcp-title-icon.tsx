import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { McpServerIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { requestSettings } from '@/features/settings/settings-requests'
import { useSettings } from '@/features/settings/settings-queries'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import type { MailxClient } from '@/lib/mailx-client'
import { mcpClientGroups, mcpStatusText } from './mcp-status-text'
import { useMcpStatus } from './use-mcp-status'

/**
 * The MCP server's state in the title bar, only while the server is switched on.
 * A green dot means a client is connected; a red dot reports a failure.
 * Starting or running without clients has no dot. The label also states the status.
 */
export function McpTitleIcon({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const status = useMcpStatus(client)
  const visible = Boolean(settings.data?.settings.mcp.enabled)
  const clients = status?.state === 'running' ? mcpClientGroups(status.clients) : []
  const text = status?.state === 'running' && clients.length === 0 ? t('mcpStatusRunningNone') : mcpStatusText(status, true)
  const label = t('mcpTitleLabel', { status: text })
  const dot = status?.state === 'running' && status.clients.length > 0 ? 'bg-emerald-500' : status?.state === 'failed' ? 'bg-destructive' : null
  const dotSeverity = status?.state === 'failed' ? 'error' : status?.state === 'running' && status.clients.length > 0 ? 'success' : undefined
  const overflowLabel = clients.length > 0 ? `${label} · ${t('mcpTitleConnected', { names: clients.join(t('mcpClientSeparator')) })}` : label
  return (
    <TitleBarActions
      side="trailing"
      order={-2}
      visible={visible}
      overflow={{
        id: 'mcp',
        priority: 2,
        label: overflowLabel,
        icon: <HugeiconsIcon icon={McpServerIcon} strokeWidth={2} />,
        dot,
        dotSeverity,
        onSelect: () => requestSettings({ section: 'mcp' }),
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={<Button variant="ghost" size="icon-sm" aria-label={label} onClick={() => requestSettings({ section: 'mcp' })} />}
        >
          <span className="relative flex">
            <HugeiconsIcon icon={McpServerIcon} strokeWidth={2} />
            {dot && <span aria-hidden data-testid="mcp-status-dot" className={`absolute -top-0.5 -right-0.5 size-1.5 rounded-full ring-2 ring-background ${dot}`} />}
          </span>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          <div className="flex flex-col gap-0.5">
            <span>{label}</span>
            {clients.length > 0 && <span>{t('mcpTitleConnected', { names: clients.join(t('mcpClientSeparator')) })}</span>}
          </div>
        </TooltipContent>
      </Tooltip>
    </TitleBarActions>
  )
}
