import type { AssistantPurpose } from '@/generated/accounts'
import { assistantTarget, summaryTarget } from '@/features/ai/assistant-target'
import { useAiState } from '@/features/settings/ai-queries'
import { useSettings } from '@/features/settings/settings-queries'
import type { MailxClient } from '@/lib/mailx-client'

/**
 * Whether the assistant can be used now: it is on in the settings and the model it would use still has
 * its connection (`assistantTarget` / `summaryTarget`). Nothing is asked of the host until the assistant
 * is on. `service` names the connection, for the consent dialog.
 */
export function useAssistantUsable(
  client: MailxClient,
  purpose: AssistantPurpose = 'chat',
): { usable: boolean; service: string; separateSummaryConnection: boolean } {
  const settings = useSettings(client)
  const assistant = settings.data?.settings.assistant
  const on = assistant?.enabled === true
  const ai = useAiState(client, on)
  const chat = on ? assistantTarget(ai.data, assistant) : null
  const target = on ? (purpose === 'summary' ? summaryTarget(ai.data, assistant) : chat) : null
  const separateSummaryConnection =
    purpose === 'summary' &&
    target !== null &&
    chat !== null &&
    target.connection.id !== chat.connection.id
  return { usable: target !== null, service: target?.connection.name ?? '', separateSummaryConnection }
}
