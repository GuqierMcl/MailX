import type { McpClientConfig } from './types'

/** The snippet clients paste into their `mcpServers` configuration. */
export function mcpClientSnippet(config: McpClientConfig, name: 'mailx' | 'mailx-assistant' = 'mailx'): string {
  return JSON.stringify({ mcpServers: { [name]: { command: config.command, args: config.args } } }, null, 2)
}
