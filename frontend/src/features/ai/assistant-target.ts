import type { AiConnectionState, AiModelRef, AiState, AssistantSettings } from '@/generated/accounts'

/** The model the assistant chat would use now: its own choice, else the default, as long as the connection still exists. */
export function assistantTarget(ai: AiState | undefined, assistant: Pick<AssistantSettings, 'model'> | undefined): { model: AiModelRef; connection: AiConnectionState } | null {
  const model = assistant?.model ?? ai?.defaultModel ?? null
  const connection = model ? ai?.connections.find((entry) => entry.id === model.connectionId) : undefined
  return model && connection ? { model, connection } : null
}

/** The model summaries, action items and compose assist would use now: `summaryModel`, else `model`, else `defaultModel`. */
export function summaryTarget(
  ai: AiState | undefined,
  assistant: Pick<AssistantSettings, 'model' | 'summaryModel'> | undefined,
): { model: AiModelRef; connection: AiConnectionState } | null {
  for (const model of [assistant?.summaryModel, assistant?.model, ai?.defaultModel]) {
    if (!model) continue
    const connection = ai?.connections.find((entry) => entry.id === model.connectionId)
    if (connection) return { model, connection }
  }
  return null
}
