import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { AiModelRef, AiState, ThinkingLevel } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateAssistant, useUpdateTranslation } from './settings-queries'

export type ThinkingPurpose = 'assistant' | 'summary' | 'translation'

type Level = Exclude<ThinkingLevel, object>
type Choice = Level | 'budget'

function resolvePurposeModel(
  purpose: ThinkingPurpose,
  ai: AiState,
  assistantModel: AiModelRef | null | undefined,
  summaryModel: AiModelRef | null | undefined,
): AiModelRef | null {
  const valid = (model: AiModelRef | null | undefined) =>
    model && ai.connections.some((c) => c.id === model.connectionId) ? model : null
  if (purpose === 'translation') return valid(ai.translationModel) ?? valid(ai.defaultModel)
  if (purpose === 'summary') return valid(summaryModel) ?? valid(assistantModel) ?? valid(ai.defaultModel)
  return valid(assistantModel) ?? valid(ai.defaultModel)
}

/**
 * Compact per-purpose thinking level control paired with its module's model selector.
 * Reads and writes `assistant.reasoning` (chat), `assistant.summaryReasoning` (summary & writing),
 * or `translation.reasoning` (translation).
 */
export function ThinkingControl({
  purpose,
  ai,
  client,
  disabled = false,
  ariaLabel,
  id,
}: {
  purpose: ThinkingPurpose
  ai: AiState
  client: MailxClient
  disabled?: boolean
  ariaLabel: string
  id: string
}) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const translation = useUpdateTranslation(client)
  const assistant = useUpdateAssistant(client)
  const prefs = settings.data?.settings
  if (!prefs) return null

  const model = resolvePurposeModel(purpose, ai, prefs.assistant.model, prefs.assistant.summaryModel)
  const connection = ai.connections.find((c) => c.id === model?.connectionId)
  const metadata = model?.reasoning
  const scope =
    metadata &&
    model &&
    connection &&
    JSON.stringify([connection.id, connection.baseUrl, connection.protocol, connection.providerId, metadata.owner, model.modelId])
  const valid = Boolean(metadata && metadata.scope === scope)
  const reasoningMap =
    purpose === 'translation'
      ? prefs.translation.reasoning
      : purpose === 'summary'
        ? prefs.assistant.summaryReasoning
        : prefs.assistant.reasoning
  const saved = (scope && reasoningMap?.[scope]) || null
  const update = purpose === 'translation' ? translation : assistant

  const saveLevel = (level: ThinkingLevel) => {
    if (!scope || !valid) return
    if (purpose === 'translation') {
      translation.mutate({ reasoning: { ...prefs.translation.reasoning, [scope]: level } })
    } else if (purpose === 'summary') {
      assistant.mutate({ summaryReasoning: { ...prefs.assistant.summaryReasoning, [scope]: level } })
    } else {
      assistant.mutate({ reasoning: { ...prefs.assistant.reasoning, [scope]: level } })
    }
  }

  return (
    <div className="flex flex-col items-end gap-1.5">
      <ThinkingSelectInner
        key={`${purpose}:${metadata?.scope ?? model?.modelId ?? 'none'}`}
        id={id}
        ariaLabel={ariaLabel}
        purpose={purpose}
        model={model}
        valid={valid}
        anthropic={connection?.protocol === 'anthropic'}
        saved={saved}
        busy={update.isPending}
        disabled={disabled}
        onChange={saveLevel}
      />
      {purpose === 'translation' ? (
        <SettingsSaveError update={translation} fields={['reasoning']} />
      ) : (
        <SettingsSaveError update={assistant} fields={[purpose === 'summary' ? 'summaryReasoning' : 'reasoning']} />
      )}
      {model && !valid && (
        <span className="max-w-56 text-right text-[11px] text-muted-foreground">
          {t('thinkingUnknownCompact')}
        </span>
      )}
    </div>
  )
}

/** Standalone row rendered inside `TranslationPane` when translation uses AI. */
export function TranslationThinkingRow({ ai, client }: { ai: AiState; client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const translation = useUpdateTranslation(client)
  const prefs = settings.data?.settings
  if (!prefs) return null

  const model = resolvePurposeModel('translation', ai, prefs.assistant.model, prefs.assistant.summaryModel)
  const connection = ai.connections.find((c) => c.id === model?.connectionId)
  const metadata = model?.reasoning
  const scope =
    metadata &&
    model &&
    connection &&
    JSON.stringify([connection.id, connection.baseUrl, connection.protocol, connection.providerId, metadata.owner, model.modelId])
  const valid = Boolean(metadata && metadata.scope === scope)
  const saved = (scope && prefs.translation.reasoning?.[scope]) || null

  return (
    <>
      <SettingsRow
        label={t('thinkingLevelLabel')}
        htmlFor="translation.thinking"
        description={valid ? t('thinkingHint') : t('thinkingUnknown')}
      >
        <ThinkingSelectInner
          key={metadata?.scope ?? model?.modelId ?? 'none'}
          id="translation.thinking"
          ariaLabel={t('thinkingTranslation')}
          purpose="translation"
          model={model}
          valid={valid}
          anthropic={connection?.protocol === 'anthropic'}
          saved={saved}
          busy={translation.isPending}
          disabled={!model}
          onChange={(level) => {
            if (scope && valid) {
              translation.mutate({ reasoning: { ...prefs.translation.reasoning, [scope]: level } })
            }
          }}
        />
      </SettingsRow>
      <SettingsSaveError update={translation} fields={['reasoning']} />
    </>
  )
}

function ThinkingSelectInner({
  id,
  ariaLabel,
  purpose,
  model,
  valid,
  anthropic,
  saved,
  busy,
  disabled,
  onChange,
}: {
  id: string
  ariaLabel: string
  purpose: ThinkingPurpose
  model: AiModelRef | null
  valid: boolean
  anthropic: boolean
  saved: ThinkingLevel | null
  busy: boolean
  disabled: boolean
  onChange: (level: ThinkingLevel) => void
}) {
  const { t } = useTranslation('settings')
  const caps = valid ? model?.reasoning?.capabilities : null
  const min = caps?.minBudget ?? 1024
  const max = Math.min(caps?.maxBudget ?? 4294967295, (model?.outputLength ?? 4096) - 1024)
  const hasBudget = anthropic && caps?.minBudget != null && max >= min
  const choices = new Set<Choice>(['default'])
  if (caps?.toggle || hasBudget) {
    choices.add('none')
    choices.add('enabled')
  }
  for (const level of caps?.efforts ?? []) {
    if (typeof level === 'string') choices.add(level)
  }
  if (hasBudget) choices.add('budget')
  const fallback =
    (purpose === 'translation' || purpose === 'summary') && choices.has('none') ? 'none' : 'default'
  const selected = saved && typeof saved === 'object' ? 'budget' : saved ?? fallback
  const value = choices.has(selected) ? selected : fallback
  const [draft, setDraft] = useState<string | null>(null)
  const budget = draft ?? String(typeof saved === 'object' && saved ? saved.budget : min)
  const labels = Object.fromEntries([...choices].map((choice) => [choice, t(`thinking_${choice}`)]))

  return (
    <div className="flex flex-col items-end gap-1.5">
      <Select<Choice>
        value={value}
        items={labels}
        disabled={disabled || busy || choices.size === 1}
        onValueChange={(next: Choice | null) => {
          setDraft(null)
          if (next) onChange(next === 'budget' ? { budget: min } : next)
        }}
      >
        <SelectTrigger id={id} aria-label={ariaLabel} className="w-32">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {[...choices].map((choice) => (
            <SelectItem key={choice} value={choice}>
              {labels[choice]}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {value === 'budget' && (
        <form
          className="flex gap-1"
          onSubmit={(e) => {
            e.preventDefault()
            const n = Number(budget)
            if (Number.isInteger(n) && n >= min && n <= max) onChange({ budget: n })
          }}
        >
          <Input
            aria-label={t('thinking_budget')}
            className="w-28"
            type="number"
            min={min}
            max={max}
            step={1}
            required
            value={budget}
            onChange={(e) => setDraft(e.target.value)}
          />
          <Button type="submit" size="sm" variant="outline" disabled={busy || disabled}>
            {t('thinkingApply')}
          </Button>
        </form>
      )}
    </div>
  )
}
