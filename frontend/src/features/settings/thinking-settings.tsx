import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { AiModelRef, AiState, ThinkingLevel } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SettingsGroup, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateAssistant, useUpdateTranslation } from './settings-queries'

type Level = Exclude<ThinkingLevel, object>
type Choice = Level | 'budget'

export function ThinkingSettings({ ai, client }: { ai: AiState; client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const translation = useUpdateTranslation(client)
  const assistant = useUpdateAssistant(client)
  const prefs = settings.data?.settings
  if (!prefs) return null
  const own = prefs.assistant.model
  const assistantModel = ai.connections.some(c => c.id === own?.connectionId) ? own : ai.defaultModel
  return <SettingsGroup title={t('thinkingTitle')}>
    {(['translation', 'assistant'] as const).map(purpose => {
      const model = purpose === 'assistant' ? assistantModel : ai.translationModel ?? ai.defaultModel
      const connection = ai.connections.find(c => c.id === model?.connectionId)
      const metadata = model?.reasoning
      const scope = metadata && model && connection && JSON.stringify([connection.id, connection.baseUrl, connection.protocol, connection.providerId, metadata.owner, model.modelId])
      const valid = Boolean(metadata && metadata.scope === scope)
      const saved = (scope && prefs[purpose].reasoning?.[scope]) || null
      const update = purpose === 'assistant' ? assistant : translation
      return <div key={purpose}>
        <ThinkingRow key={metadata?.scope ?? model?.modelId} purpose={purpose} model={model}
          valid={valid} anthropic={connection?.protocol === 'anthropic'} saved={saved} busy={update.isPending}
          onChange={level => { if (scope && valid) update.mutate({ reasoning: { ...prefs[purpose].reasoning, [scope]: level } }) }} />
        <SettingsSaveError update={update} fields={['reasoning']} />
      </div>
    })}
  </SettingsGroup>
}

function ThinkingRow({ purpose, model, valid, anthropic, saved, busy, onChange }: {
  purpose: 'translation' | 'assistant'; model: AiModelRef | null; valid: boolean; anthropic: boolean
  saved: ThinkingLevel | null; busy: boolean; onChange: (level: ThinkingLevel) => void
}) {
  const { t } = useTranslation('settings')
  const caps = valid ? model?.reasoning?.capabilities : null
  const min = caps?.minBudget ?? 1024
  const max = Math.min(caps?.maxBudget ?? 4294967295, (model?.outputLength ?? 4096) - 1024)
  const hasBudget = anthropic && caps?.minBudget != null && max >= min
  const choices = new Set<Choice>(['default'])
  if (caps?.toggle || hasBudget) { choices.add('none'); choices.add('enabled') }
  for (const level of caps?.efforts ?? []) if (typeof level === 'string') choices.add(level)
  if (hasBudget) choices.add('budget')
  const fallback = purpose === 'translation' && choices.has('none') ? 'none' : 'default'
  const selected = saved && typeof saved === 'object' ? 'budget' : saved ?? fallback
  const value = choices.has(selected) ? selected : fallback
  const [draft, setDraft] = useState<string | null>(null)
  const budget = draft ?? String(typeof saved === 'object' && saved ? saved.budget : min)
  const label = t(purpose === 'assistant' ? 'thinkingAssistant' : 'thinkingTranslation')
  const id = `thinking-${purpose}`
  const labels = Object.fromEntries([...choices].map(choice => [choice, t(`thinking_${choice}`)]))
  return <SettingsRow label={label} htmlFor={id} description={choices.size > 1 ? t('thinkingHint') : t('thinkingUnknown')}>
    <div className="flex flex-col items-end gap-2">
      <Select<Choice> value={value} items={labels} disabled={busy || choices.size === 1}
        onValueChange={(next: Choice | null) => {
          setDraft(null)
          if (next) onChange(next === 'budget' ? { budget: min } : next)
        }}>
        <SelectTrigger id={id} className="w-36"><SelectValue /></SelectTrigger>
        <SelectContent>{[...choices].map(choice => <SelectItem key={choice} value={choice}>{labels[choice]}</SelectItem>)}</SelectContent>
      </Select>
      {value === 'budget' && <form className="flex gap-1" onSubmit={e => {
        e.preventDefault()
        const n = Number(budget)
        if (Number.isInteger(n) && n >= min && n <= max) onChange({ budget: n })
      }}>
        <Input aria-label={t('thinking_budget')} className="w-28" type="number" min={min} max={max} step={1} required value={budget} onChange={e => setDraft(e.target.value)} />
        <Button type="submit" size="sm" variant="outline" disabled={busy}>{t('thinkingApply')}</Button>
      </form>}
    </div>
  </SettingsRow>
}
