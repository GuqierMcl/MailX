import { McpTitleIcon } from '@/features/mcp/mcp-title-icon'
import { ThemeToggle } from '@/features/settings/theme-toggle'
import type { MailxClient } from '@/lib/mailx-client'
import { UpdateIndicator } from './update-indicator'
import { useUpdater } from './updater-context'

/** The MCP status icon, the update button and the theme toggle share the trailing slot, in that order. */
export function UpdaterTitleBar({ client }: { client: MailxClient }) {
  const { snapshot, openDialog, checksEnabled } = useUpdater()
  return (
    <>
      <McpTitleIcon client={client} />
      {checksEnabled && <UpdateIndicator snapshot={snapshot} onOpen={openDialog} />}
      <ThemeToggle client={client} />
    </>
  )
}
