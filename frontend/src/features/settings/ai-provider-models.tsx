import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { keepPreviousData, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, ArrowLeft01Icon, Edit02Icon, RefreshIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import type { AiConnectionState, AiModel, AiModelConfig, AiModelRef, AiState, AiThinkingOverride } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys, settingsKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { formatTokens } from './ai-models'
import { useAiCatalog } from './ai-queries'

const CONTEXT_PRESETS = [
  { value: 'auto', tokens: null },
  { value: '8192', tokens: 8_192 },
  { value: '16384', tokens: 16_384 },
  { value: '32768', tokens: 32_768 },
  { value: '65536', tokens: 65_536 },
  { value: '131072', tokens: 131_072 },
  { value: '200000', tokens: 200_000 },
  { value: '262144', tokens: 262_144 },
  { value: '1048576', tokens: 1_048_576 },
] as const

const OUTPUT_PRESETS = [
  { value: 'auto', tokens: null },
  { value: '4096', tokens: 4_096 },
  { value: '8192', tokens: 8_192 },
  { value: '16384', tokens: 16_384 },
  { value: '32768', tokens: 32_768 },
  { value: '65536', tokens: 65_536 },
  { value: '131072', tokens: 131_072 },
] as const

const MIN_CONTEXT = 1_024
const MAX_CONTEXT = 10_000_000
const MIN_OUTPUT = 256
const MAX_OUTPUT = 1_000_000
const DEFAULT_UNKNOWN_CONTEXT_LABEL = '64K'

function roundSampling(value: number): number {
  const rounded = Math.round(value * 10_000) / 10_000
  return Object.is(rounded, -0) ? 0 : rounded
}

type ToolCallMode = 'auto' | 'yes' | 'no'
type ThinkingMode = 'auto' | 'unsupported' | 'toggle' | 'effort' | 'budget'
type TestState = { kind: 'idle' } | { kind: 'running' } | { kind: 'works'; seconds: string } | { kind: 'failed'; reason: string }

type EditorTarget =
  | { kind: 'add' }
  | { kind: 'edit'; model: AiModel; config?: AiModelConfig }

function initialTokenChoice(
  value: number | undefined,
  presets: readonly { value: string; tokens: number | null }[],
): { select: string; custom: string } {
  if (value === undefined) return { select: 'auto', custom: '' }
  const match = presets.find((entry) => entry.tokens === value)
  return match ? { select: match.value, custom: '' } : { select: 'custom', custom: String(value) }
}

/**
 * Way-A per-provider model manager inside `AiProviderDialog`:
 * fetch & cache `/models`, add custom models, edit display names / context window /
 * max output / tool-calling / thinking overrides, and test individual models inline.
 */
export function ProviderModelsManager({ client, connection, onState }: {
  client: MailxClient
  connection: AiConnectionState
  onState: (state: AiState) => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const catalog = useAiCatalog(client, true)
  const catalogVersion = catalog.data?.updatedAt ?? null
  const [search, setSearch] = useState('')
  const [fetching, setFetching] = useState(false)
  const [fetchError, setFetchError] = useState<string | null>(null)
  const [fetchNotice, setFetchNotice] = useState<string | null>(null)
  const [editor, setEditor] = useState<EditorTarget | null>(null)

  const localModels = useQuery({
    queryKey: aiKeys.models(connection.id, 'local', catalogVersion),
    queryFn: () => client.aiListModels(connection.id, 'local'),
    staleTime: 0,
    gcTime: 0,
  })

  const configuredMap = new Map((connection.models ?? []).map((entry) => [entry.id, entry]))

  const refreshModels = async () => {
    setFetching(true)
    setFetchError(null)
    setFetchNotice(null)
    try {
      const live = await client.aiListModels(connection.id, 'provider')
      const nextState = await client.aiState()
      onState(nextState)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: aiKeys.all }),
        queryClient.invalidateQueries({ queryKey: settingsKeys.all }),
      ])
      if (live === null) {
        setFetchNotice(t('settings:aiModelListingUnsupported'))
      } else {
        setFetchNotice(t('settings:aiFetchedCount', { count: live.length }))
      }
    } catch (error: unknown) {
      setFetchError(errorText(error))
    } finally {
      setFetching(false)
    }
  }

  if (editor !== null) {
    return (
      <ModelConfigEditor
        client={client}
        connection={connection}
        target={editor}
        onBack={() => setEditor(null)}
        onSaved={(nextState) => {
          onState(nextState)
          void queryClient.invalidateQueries({ queryKey: aiKeys.all })
          void queryClient.invalidateQueries({ queryKey: settingsKeys.all })
          setEditor(null)
        }}
      />
    )
  }

  const allModels = localModels.data ?? []
  const query = search.trim().toLowerCase()
  const filtered = query === ''
    ? allModels
    : allModels.filter((model) =>
        model.id.toLowerCase().includes(query) ||
        model.name.toLowerCase().includes(query) ||
        (model.ownedBy?.toLowerCase().includes(query) ?? false),
      )

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex items-center gap-2">
        <Input
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          placeholder={t('settings:aiModelsFilterPlaceholder')}
          aria-label={t('settings:aiModelsFilterPlaceholder')}
          className="h-8 flex-1 text-sm"
        />
        <Button type="button" variant="outline" size="sm" disabled={fetching} onClick={() => void refreshModels()}>
          <HugeiconsIcon icon={RefreshIcon} strokeWidth={2} className={cn('size-3.5', fetching && 'animate-spin')} aria-hidden="true" />
          <span>{fetching ? t('settings:aiFetchingModels') : t('settings:aiFetchModels')}</span>
        </Button>
        <Button type="button" variant="outline" size="sm" onClick={() => setEditor({ kind: 'add' })}>
          <HugeiconsIcon icon={Add01Icon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
          <span>{t('settings:aiAddModel')}</span>
        </Button>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <span>
          {connection.cachedModelCount !== undefined
            ? t('settings:aiModelsCachedSummary', { count: connection.cachedModelCount })
            : connection.modelsUnsupported
              ? t('settings:aiModelListingUnsupported')
              : t('settings:aiModelsNotFetchedYet')}
          {(connection.models?.length ?? 0) > 0 && ` · ${t('settings:aiModelsCustomCount', { count: connection.models?.length ?? 0 })}`}
        </span>
        {fetchNotice && <span role="status">{fetchNotice}</span>}
      </div>

      {fetchError && <p role="alert" className="text-xs text-destructive">{fetchError}</p>}

      <div className="min-h-0 flex-1 overflow-y-auto rounded-xl ring-1 ring-foreground/10">
        {localModels.isPending ? (
          <div className="flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground">
            <Spinner className="size-4" />{t('settings:aiModelLoading')}
          </div>
        ) : filtered.length === 0 ? (
          <div className="flex flex-col items-center gap-2 px-4 py-8 text-center text-xs text-muted-foreground">
            <p>{query ? t('settings:aiModelsNoMatch') : t('settings:aiModelsEmpty')}</p>
            <Button type="button" variant="outline" size="xs" onClick={() => setEditor({ kind: 'add' })}>
              {t('settings:aiAddModel')}
            </Button>
          </div>
        ) : (
          <ul className="flex flex-col divide-y divide-foreground/5 p-1">
            {filtered.map((model) => {
              const cfg = configuredMap.get(model.id)
              return (
                <li key={model.id} className="flex items-center gap-2 rounded-lg px-2.5 py-2 hover:bg-muted/40">
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <div className="flex items-center gap-1.5">
                      <span className="truncate text-sm font-medium" title={model.name}>{model.name}</span>
                      {model.source === 'custom' && (
                        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                          {t('settings:aiModelBadgeCustom')}
                        </span>
                      )}
                      {model.source !== 'custom' && cfg && (
                        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                          {t('settings:aiModelBadgeOverridden')}
                        </span>
                      )}
                      {model.source === 'catalog' && !cfg && (
                        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                          {t('settings:aiModelBadgePreset')}
                        </span>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground">
                      <span className="truncate font-mono select-text" title={model.id}>{model.id}</span>
                      {model.contextLength !== null && (
                        <span>{t('settings:aiContextHint', { size: formatTokens(model.contextLength) })}</span>
                      )}
                      {model.outputLength !== null && (
                        <span>{t('settings:aiOutputHint', { size: formatTokens(model.outputLength) })}</span>
                      )}
                      {model.temperature !== undefined && (
                        <span>{t('settings:aiTemperatureHint', { value: model.temperature })}</span>
                      )}
                      {model.topP !== undefined && (
                        <span>{t('settings:aiTopPHint', { value: model.topP })}</span>
                      )}
                    </div>
                  </div>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t('settings:aiEditModelNamed', { name: model.name })}
                    onClick={() => setEditor({ kind: 'edit', model, config: cfg })}
                  >
                    <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} className="size-3.5" />
                  </Button>
                </li>
              )
            })}
          </ul>
        )}
      </div>
    </div>
  )
}

function ModelConfigEditor({ client, connection, target, standalone = false, loadingBase = false, onBack, onSaved }: {
  client: MailxClient
  connection: AiConnectionState
  target: EditorTarget
  standalone?: boolean
  loadingBase?: boolean
  onBack: () => void
  onSaved: (state: AiState) => void
}) {
  useTranslation()
  const isAdd = target.kind === 'add'
  const existingConfig = target.kind === 'edit' ? target.config : undefined
  const baseModel = target.kind === 'edit' ? target.model : null
  const maxTemperature = connection.protocol === 'anthropic' ? 1 : 2
  const hasContextOverride = existingConfig?.contextLength !== undefined
  const hasOutputOverride = existingConfig?.outputLength !== undefined

  const [modelId, setModelId] = useState(baseModel?.id ?? '')
  const [displayName, setDisplayName] = useState(existingConfig?.name ?? '')

  const initContext = initialTokenChoice(existingConfig?.contextLength, CONTEXT_PRESETS)
  const [contextSelect, setContextSelect] = useState(initContext.select)
  const [contextCustom, setContextCustom] = useState(initContext.custom)

  const initOutput = initialTokenChoice(existingConfig?.outputLength, OUTPUT_PRESETS)
  const [outputSelect, setOutputSelect] = useState(initOutput.select)
  const [outputCustom, setOutputCustom] = useState(initOutput.custom)

  const [temperatureInput, setTemperatureInput] = useState(
    existingConfig?.temperature !== undefined ? String(existingConfig.temperature) : '',
  )
  const [topPInput, setTopPInput] = useState(
    existingConfig?.topP !== undefined ? String(existingConfig.topP) : '',
  )

  const [toolCall, setToolCall] = useState<ToolCallMode>(
    existingConfig?.toolCall === true ? 'yes' : existingConfig?.toolCall === false ? 'no' : 'auto',
  )
  const [thinkingMode, setThinkingMode] = useState<ThinkingMode>(() => existingConfig?.thinking?.mode ?? 'auto')
  const [minBudget, setMinBudget] = useState(() =>
    existingConfig?.thinking?.mode === 'budget' ? String(existingConfig.thinking.minBudget) : '1024',
  )
  const [maxBudget, setMaxBudget] = useState(() =>
    existingConfig?.thinking?.mode === 'budget' && existingConfig.thinking.maxBudget !== undefined
      ? String(existingConfig.thinking.maxBudget)
      : '',
  )

  const [saving, setSaving] = useState(false)
  const [removing, setRemoving] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const [test, setTest] = useState<TestState>({ kind: 'idle' })

  const resolveTokens = (
    select: string,
    custom: string,
    presets: readonly { value: string; tokens: number | null }[],
    min: number,
    max: number,
  ): { ok: true; value: number | undefined } | { ok: false } => {
    if (select === 'auto') return { ok: true, value: undefined }
    if (select !== 'custom') {
      const found = presets.find((p) => p.value === select)
      return { ok: true, value: found?.tokens ?? undefined }
    }
    const parsed = Number(custom.trim())
    if (!Number.isInteger(parsed) || parsed < min || parsed > max) return { ok: false }
    return { ok: true, value: parsed }
  }

  const resolveSampling = (
    raw: string,
    min: number,
    max: number,
  ): { ok: true; value: number | undefined } | { ok: false } => {
    const trimmed = raw.trim()
    if (trimmed === '') return { ok: true, value: undefined }
    const parsed = Number(trimmed)
    if (!Number.isFinite(parsed) || parsed < min || parsed > max) return { ok: false }
    return { ok: true, value: roundSampling(parsed) }
  }

  const contextResult = resolveTokens(contextSelect, contextCustom, CONTEXT_PRESETS, MIN_CONTEXT, MAX_CONTEXT)
  const outputResult = resolveTokens(outputSelect, outputCustom, OUTPUT_PRESETS, MIN_OUTPUT, MAX_OUTPUT)
  const temperatureResult = resolveSampling(temperatureInput, 0, maxTemperature)
  const topPResult = resolveSampling(topPInput, 0, 1)

  const resolveThinking = (): { ok: true; value: AiThinkingOverride | undefined } | { ok: false } => {
    if (thinkingMode === 'auto') return { ok: true, value: undefined }
    if (thinkingMode === 'unsupported') return { ok: true, value: { mode: 'unsupported' } }
    if (thinkingMode === 'toggle') return { ok: true, value: { mode: 'toggle' } }
    if (thinkingMode === 'effort') {
      return { ok: true, value: { mode: 'effort', levels: ['none', 'low', 'medium', 'high', 'max'] } }
    }
    const min = Number(minBudget.trim())
    if (!Number.isInteger(min) || min < 1024) return { ok: false }
    const maxTrimmed = maxBudget.trim()
    if (maxTrimmed === '') return { ok: true, value: { mode: 'budget', minBudget: min } }
    const max = Number(maxTrimmed)
    if (!Number.isInteger(max) || max < min) return { ok: false }
    return { ok: true, value: { mode: 'budget', minBudget: min, maxBudget: max } }
  }

  const thinkingResult = resolveThinking()
  const trimmedId = modelId.trim()
  const valid =
    trimmedId !== '' &&
    contextResult.ok &&
    outputResult.ok &&
    temperatureResult.ok &&
    topPResult.ok &&
    thinkingResult.ok

  const handleSave = (event: FormEvent) => {
    event.preventDefault()
    if (!valid || saving || removing || loadingBase) return
    const config: AiModelConfig = {
      id: trimmedId,
      ...(displayName.trim() !== '' ? { name: displayName.trim() } : {}),
      ...(contextResult.value !== undefined ? { contextLength: contextResult.value } : {}),
      ...(outputResult.value !== undefined ? { outputLength: outputResult.value } : {}),
      ...(toolCall === 'yes' ? { toolCall: true } : toolCall === 'no' ? { toolCall: false } : {}),
      ...(thinkingResult.value !== undefined ? { thinking: thinkingResult.value } : {}),
      ...(temperatureResult.value !== undefined ? { temperature: temperatureResult.value } : {}),
      ...(topPResult.value !== undefined ? { topP: topPResult.value } : {}),
    }
    const hasOverrides =
      config.name !== undefined ||
      config.contextLength !== undefined ||
      config.outputLength !== undefined ||
      config.toolCall !== undefined ||
      config.thinking !== undefined ||
      config.temperature !== undefined ||
      config.topP !== undefined
    if (!isAdd && (standalone || (baseModel && baseModel.source !== 'custom')) && !hasOverrides) {
      if (!existingConfig) {
        onBack()
        return
      }
      setSaving(true)
      setFailure(null)
      client.aiRemoveModel(connection.id, trimmedId).then(
        onSaved,
        (error: unknown) => {
          setFailure(errorText(error))
          setSaving(false)
        },
      )
      return
    }
    setSaving(true)
    setFailure(null)
    client.aiSaveModel({ connectionId: connection.id, model: config }).then(
      onSaved,
      (error: unknown) => {
        setFailure(errorText(error))
        setSaving(false)
      },
    )
  }

  const handleRemove = () => {
    if (!existingConfig || saving || removing) return
    setRemoving(true)
    setFailure(null)
    client.aiRemoveModel(connection.id, existingConfig.id).then(
      onSaved,
      (error: unknown) => {
        setFailure(errorText(error))
        setRemoving(false)
      },
    )
  }

  const runTest = () => {
    if (!trimmedId || test.kind === 'running') return
    setTest({ kind: 'running' })
    client.aiTest(connection.id, trimmedId).then(
      ({ latencyMs }) => setTest({ kind: 'works', seconds: (latencyMs / 1000).toFixed(1) }),
      (error: unknown) => setTest({ kind: 'failed', reason: errorText(error) }),
    )
  }

  const contextItems: Record<string, string> = {
    auto: !hasContextOverride && baseModel?.contextLength
      ? t('settings:aiOptionAutoWithValue', { value: formatTokens(baseModel.contextLength) })
      : !hasContextOverride
        ? t('settings:aiOptionAutoDefaultContext', { value: DEFAULT_UNKNOWN_CONTEXT_LABEL })
        : t('settings:aiOptionAuto'),
    '8192': '8K (8,192)',
    '16384': '16K (16,384)',
    '32768': '32K (32,768)',
    '65536': '64K (65,536)',
    '131072': '128K (131,072)',
    '200000': '200K (200,000)',
    '262144': '256K (262,144)',
    '1048576': '1M (1,048,576)',
    custom: t('settings:aiOptionCustom'),
  }

  const outputItems: Record<string, string> = {
    auto: !hasOutputOverride && baseModel?.outputLength
      ? t('settings:aiOptionAutoWithValue', { value: formatTokens(baseModel.outputLength) })
      : t('settings:aiOptionAuto'),
    '4096': '4K (4,096)',
    '8192': '8K (8,192)',
    '16384': '16K (16,384)',
    '32768': '32K (32,768)',
    '65536': '64K (65,536)',
    '131072': '128K (131,072)',
    custom: t('settings:aiOptionCustom'),
  }

  const toolItems: Record<ToolCallMode, string> = {
    auto: t('settings:aiOptionAuto'),
    yes: t('settings:aiToolCallSupported'),
    no: t('settings:aiToolCallUnsupported'),
  }

  const thinkingItems: Record<string, string> = {
    auto: t('settings:aiOptionAuto'),
    unsupported: t('settings:aiThinkingOverrideUnsupported'),
    toggle: t('settings:aiThinkingOverrideToggle'),
    effort: t('settings:aiThinkingOverrideEffort'),
    ...(connection.protocol === 'anthropic' ? { budget: t('settings:aiThinkingOverrideBudget') } : {}),
  }

  return (
    <form className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-0.5 py-0.5" onSubmit={handleSave}>
      {!standalone && (
        <div className="flex items-center gap-2">
          <Button type="button" variant="ghost" size="xs" onClick={onBack} className="-ml-1.5 gap-1 text-muted-foreground">
            <HugeiconsIcon icon={ArrowLeft01Icon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
            <span>{t('settings:aiBackToModels')}</span>
          </Button>
          <span className="text-sm font-medium">
            {isAdd ? t('settings:aiAddModelTitle') : t('settings:aiEditModelTitle')}
          </span>
        </div>
      )}

      <Field>
        <FieldLabel htmlFor="ai.model.id">{t('settings:aiModelFieldId')}</FieldLabel>
        <Input
          id="ai.model.id"
          value={modelId}
          disabled={!isAdd || saving}
          autoFocus={isAdd}
          autoComplete="off"
          spellCheck={false}
          placeholder={t('settings:aiModelFieldIdPlaceholder')}
          onChange={(event) => setModelId(event.target.value)}
        />
      </Field>

      <Field>
        <FieldLabel htmlFor="ai.model.name">{t('settings:aiModelFieldName')}</FieldLabel>
        <Input
          id="ai.model.name"
          value={displayName}
          disabled={saving}
          autoFocus={!isAdd}
          autoComplete="off"
          placeholder={baseModel?.name ?? (trimmedId || t('settings:aiModelFieldNamePlaceholder'))}
          onChange={(event) => setDisplayName(event.target.value)}
        />
      </Field>

      <div className="grid grid-cols-2 gap-3">
        <Field>
          <FieldLabel htmlFor="ai.model.context">{t('settings:aiModelFieldContext')}</FieldLabel>
          <Select value={contextSelect} items={contextItems} disabled={saving} onValueChange={(v: string | null) => v && setContextSelect(v)}>
            <SelectTrigger id="ai.model.context" className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(contextItems).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
          {contextSelect === 'custom' && (
            <Input
              type="number"
              min={MIN_CONTEXT}
              max={MAX_CONTEXT}
              step={1}
              aria-label={t('settings:aiModelFieldContextCustom')}
              aria-invalid={!contextResult.ok || undefined}
              placeholder="131072"
              value={contextCustom}
              disabled={saving}
              onChange={(event) => setContextCustom(event.target.value)}
            />
          )}
        </Field>

        <Field>
          <FieldLabel htmlFor="ai.model.output">{t('settings:aiModelFieldOutput')}</FieldLabel>
          <Select value={outputSelect} items={outputItems} disabled={saving} onValueChange={(v: string | null) => v && setOutputSelect(v)}>
            <SelectTrigger id="ai.model.output" className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(outputItems).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
          {outputSelect === 'custom' && (
            <Input
              type="number"
              min={MIN_OUTPUT}
              max={MAX_OUTPUT}
              step={1}
              aria-label={t('settings:aiModelFieldOutputCustom')}
              aria-invalid={!outputResult.ok || undefined}
              placeholder="8192"
              value={outputCustom}
              disabled={saving}
              onChange={(event) => setOutputCustom(event.target.value)}
            />
          )}
        </Field>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <Field>
          <FieldLabel htmlFor="ai.model.temperature">{t('settings:aiModelFieldTemperature')}</FieldLabel>
          <Input
            id="ai.model.temperature"
            type="number"
            min={0}
            max={maxTemperature}
            step="any"
            inputMode="decimal"
            aria-invalid={!temperatureResult.ok || undefined}
            placeholder={t('settings:aiSamplingDefaultPlaceholder', { range: `0–${maxTemperature}` })}
            value={temperatureInput}
            disabled={saving}
            onChange={(event) => setTemperatureInput(event.target.value)}
          />
        </Field>

        <Field>
          <FieldLabel htmlFor="ai.model.topP">{t('settings:aiModelFieldTopP')}</FieldLabel>
          <Input
            id="ai.model.topP"
            type="number"
            min={0}
            max={1}
            step="any"
            inputMode="decimal"
            aria-invalid={!topPResult.ok || undefined}
            placeholder={t('settings:aiSamplingDefaultPlaceholder', { range: '0–1' })}
            value={topPInput}
            disabled={saving}
            onChange={(event) => setTopPInput(event.target.value)}
          />
        </Field>
      </div>
      {connection.protocol === 'anthropic' && temperatureInput.trim() !== '' && topPInput.trim() !== '' && (
        <p className="text-xs text-muted-foreground">{t('settings:aiAnthropicSamplingHint')}</p>
      )}

      <div className="grid grid-cols-2 gap-3">
        <Field>
          <FieldLabel htmlFor="ai.model.toolCall">{t('settings:aiModelFieldToolCall')}</FieldLabel>
          <Select value={toolCall} items={toolItems} disabled={saving} onValueChange={(v: string | null) => { if (v === 'auto' || v === 'yes' || v === 'no') setToolCall(v) }}>
            <SelectTrigger id="ai.model.toolCall" className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(toolItems).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
        </Field>

        <Field>
          <FieldLabel htmlFor="ai.model.thinking">{t('settings:aiModelFieldThinking')}</FieldLabel>
          <Select value={thinkingMode} items={thinkingItems} disabled={saving} onValueChange={(v: string | null) => { if (v) setThinkingMode(v as ThinkingMode) }}>
            <SelectTrigger id="ai.model.thinking" className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(thinkingItems).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
        </Field>
      </div>

      {thinkingMode === 'budget' && (
        <div className="grid grid-cols-2 gap-3 rounded-xl bg-muted/30 p-3">
          <Field>
            <FieldLabel htmlFor="ai.model.minBudget">{t('settings:aiModelFieldMinBudget')}</FieldLabel>
            <Input id="ai.model.minBudget" type="number" min={1024} step={1} value={minBudget} disabled={saving} onChange={(e) => setMinBudget(e.target.value)} />
          </Field>
          <Field>
            <FieldLabel htmlFor="ai.model.maxBudget">{t('settings:aiModelFieldMaxBudget')}</FieldLabel>
            <Input id="ai.model.maxBudget" type="number" min={1024} step={1} placeholder={t('settings:aiOptionAuto')} value={maxBudget} disabled={saving} onChange={(e) => setMaxBudget(e.target.value)} />
          </Field>
        </div>
      )}

      {test.kind === 'works' && (
        <p role="status" className="text-xs text-muted-foreground">{t('settings:aiTestWorks', { seconds: test.seconds })}</p>
      )}
      {test.kind === 'failed' && (
        <p role="alert" className="text-xs text-destructive">{test.reason}</p>
      )}
      {failure && <p role="alert" className="text-xs text-destructive">{failure}</p>}

      <div className="mt-auto flex flex-wrap items-center justify-end gap-2 pt-2">
        <Button type="button" variant="outline" size="sm" className="mr-auto" disabled={!trimmedId || test.kind === 'running' || saving} onClick={runTest}>
          {test.kind === 'running' ? t('settings:aiTestRunning') : t('settings:aiTest')}
        </Button>
        {existingConfig && (
          <Button type="button" variant="ghost" size="sm" className="text-destructive hover:text-destructive" disabled={saving || removing || loadingBase} onClick={handleRemove}>
            {!standalone && baseModel?.source === 'custom' ? t('settings:aiDeleteModel') : t('settings:aiResetModelOverrides')}
          </Button>
        )}
        <Button type="button" variant="ghost" size="sm" disabled={saving || removing} onClick={onBack}>
          {t('settings:aiCancel')}
        </Button>
        <Button type="submit" size="sm" disabled={!valid || saving || removing || loadingBase}>
          {saving && <Spinner />}
          {t('settings:aiSaveModel')}
        </Button>
      </div>
    </form>
  )
}

/**
 * Focused modal editor for tuning a currently selected model's parameters
 * (context window, max output, temperature, top_p, tool calling, reasoning)
 * directly from Settings → AI → Models & Thinking, including manually typed IDs.
 */
export function AiModelParamsDialog({
  client,
  connection,
  modelRef,
  onState,
  onClose,
}: {
  client: MailxClient
  connection: AiConnectionState
  modelRef: AiModelRef
  onState: (state: AiState) => void
  onClose: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const catalog = useAiCatalog(client, true)
  const catalogVersion = catalog.data?.updatedAt ?? null
  const localModels = useQuery({
    queryKey: aiKeys.models(connection.id, 'local', catalogVersion),
    queryFn: () => client.aiListModels(connection.id, 'local'),
    placeholderData: keepPreviousData,
    staleTime: 0,
    gcTime: 0,
  })
  const existingConfig = (connection.models ?? []).find((entry) => entry.id === modelRef.modelId)
  const listedModel = (localModels.data ?? []).find((entry) => entry.id === modelRef.modelId)
  const baseModel: AiModel = listedModel ?? {
    id: modelRef.modelId,
    name: modelRef.name,
    contextLength: modelRef.contextLength,
    outputLength: modelRef.outputLength,
    toolCall: modelRef.toolCall ?? null,
    temperature: modelRef.temperature,
    topP: modelRef.topP,
    reasoning: modelRef.reasoning,
    source: 'custom',
  }

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[min(660px,calc(100dvh-4rem))] flex-col gap-4 overflow-hidden sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('settings:aiEditModelTitle')}</DialogTitle>
          <DialogDescription className="truncate font-mono text-xs">{connection.name} · {modelRef.modelId}</DialogDescription>
        </DialogHeader>
        <ModelConfigEditor
          key={`${connection.id}:${modelRef.modelId}`}
          client={client}
          connection={connection}
          target={{ kind: 'edit', model: baseModel, config: existingConfig }}
          standalone
          loadingBase={localModels.isPending}
          onBack={onClose}
          onSaved={(nextState) => {
            onState(nextState)
            void queryClient.invalidateQueries({ queryKey: aiKeys.all })
            void queryClient.invalidateQueries({ queryKey: settingsKeys.all })
            onClose()
          }}
        />
      </DialogContent>
    </Dialog>
  )
}
