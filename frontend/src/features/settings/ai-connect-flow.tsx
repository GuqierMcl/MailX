import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ComputerIcon, SparklesIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Command, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Field, FieldContent, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import type { AiCatalogProvider, AiConnectionState, AiModelRef, AiProtocol, AiState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys, settingsKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { modelRef } from './ai-models'
import { ModelList } from './ai-model-picker'
import { AiProviderIcon } from './ai-provider-icon'
import { type ModelPickerConnection, useAiCatalog } from './ai-queries'

const CUSTOM_ID = 'custom'

const CLOUD_ORDER_ZH = [
  'deepseek',
  'alibaba-cn',
  'openai',
  'anthropic',
  'xai',
  'moonshotai-cn',
  'siliconflow-cn',
  'zhipuai',
  'openrouter',
  'volcengine',
  'minimax-cn',
] as const

const CLOUD_ORDER_EN = [
  'openai',
  'anthropic',
  'xai',
  'openrouter',
  'deepseek',
  'alibaba-cn',
  'moonshotai-cn',
  'zhipuai',
  'siliconflow-cn',
  'volcengine',
  'minimax-cn',
] as const

export type AiConnectMode = 'settings' | 'quickSetup' | 'onboarding'

export type AiConnectStepKind = 'pick' | 'form' | 'model'

type Step =
  | { kind: 'pick' }
  | { kind: 'form'; provider: AiCatalogProvider }
  | { kind: 'model'; connection: ModelPickerConnection; baseUrl: string }

const hostOf = (baseUrl: string) => {
  try { return new URL(baseUrl).host } catch { return baseUrl }
}

function sortFeaturedCloud(providers: AiCatalogProvider[], language: string): AiCatalogProvider[] {
  const order: readonly string[] = language.startsWith('zh') ? CLOUD_ORDER_ZH : CLOUD_ORDER_EN
  const rank = (id: string) => {
    const index = order.indexOf(id)
    return index === -1 ? order.length : index
  }
  return [...providers].sort((a, b) => rank(a.id) - rank(b.id))
}

export type AiConnectCompleteInfo = {
  serviceName: string
  modelName: string
}

export type AiConnectFlowProps = {
  client: MailxClient
  state: AiState
  editing: AiConnectionState | null
  mode?: AiConnectMode
  onState: (state: AiState) => void
  onClose: () => void
  /** Called when the step changes so modal wrappers can update their title. */
  onStepChange?: (step: AiConnectStepKind) => void
  /** Called after finishing onboarding or quick setup (with consent or model saved). */
  onComplete?: (info: AiConnectCompleteInfo) => void
}

/**
 * Shared upgraded AI provider connection flow (pick provider -> connect -> choose model).
 * Used in Settings → AI (`AiProviderDialog`), the quick-connect dialog (`QuickAiSetupDialog`),
 * and Act 3 of the Welcome Island.
 */
export function AiConnectFlow({
  client,
  state,
  editing,
  mode = 'settings',
  onState,
  onClose,
  onStepChange,
  onComplete,
}: AiConnectFlowProps) {
  useTranslation()
  const catalog = useAiCatalog(client, editing === null)
  const [step, setStep] = useState<Step>(() => editing === null ? { kind: 'pick' } : {
    kind: 'form',
    provider: {
      id: editing.providerId,
      name: editing.name,
      protocol: editing.protocol,
      baseUrl: editing.baseUrl,
      builtIn: false,
    },
  })

  const go = (next: Step) => {
    setStep(next)
    onStepChange?.(next.kind)
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {step.kind === 'pick' && (
        <ProviderPick
          client={client}
          providers={catalog.data?.providers ?? []}
          loading={catalog.isPending}
          onPick={(provider) => go({ kind: 'form', provider })}
        />
      )}
      {step.kind === 'form' && (
        <ConnectionForm
          client={client}
          state={state}
          editing={editing}
          provider={step.provider}
          embedded={mode === 'onboarding'}
          onBack={editing === null ? () => go({ kind: 'pick' }) : undefined}
          onCancel={onClose}
          onSaved={(saved, verified) => {
            onState(saved.state)
            const shouldPickModel = editing === null && (mode !== 'settings' || saved.state.defaultModel === null)
            if (shouldPickModel) {
              const connection = saved.state.connections.find((entry) => entry.id === saved.connectionId)
              go({
                kind: 'model',
                baseUrl: connection?.baseUrl ?? step.provider.baseUrl,
                connection: {
                  id: saved.connectionId,
                  name: connection?.name ?? step.provider.name,
                  providerId: step.provider.id,
                  initialModels: verified ? saved.models : undefined,
                },
              })
            } else if (onComplete) {
              const connection = saved.state.connections.find((entry) => entry.id === saved.connectionId)
              onComplete({
                serviceName: connection?.name ?? step.provider.name,
                modelName: saved.state.defaultModel?.name ?? '',
              })
            } else {
              onClose()
            }
          }}
        />
      )}
      {step.kind === 'model' && (
        <ChooseModel
          client={client}
          connection={step.connection}
          mode={mode}
          onState={onState}
          onClose={onClose}
          onComplete={onComplete}
        />
      )}
    </div>
  )
}

function ProviderPick({ client, providers, loading, onPick }: {
  client: MailxClient
  providers: AiCatalogProvider[]
  loading: boolean
  onPick: (provider: AiCatalogProvider) => void
}) {
  const { i18n } = useTranslation()
  const custom: AiCatalogProvider = { id: CUSTOM_ID, name: t('settings:aiCustom'), protocol: 'openaiCompatible', baseUrl: '', builtIn: false }
  const cloudBuiltIns = sortFeaturedCloud(providers.filter((provider) => provider.builtIn && !provider.local), i18n.language)
  const localProviders = providers.filter((provider) => provider.local)
  const others = providers
    .filter((provider) => !provider.builtIn && !provider.local && provider.id !== CUSTOM_ID)
    .sort((a, b) => a.name.localeCompare(b.name))

  const cloudCard = (provider: AiCatalogProvider) => (
    <CommandItem
      key={provider.id}
      value={provider.id}
      keywords={[provider.name, provider.id]}
      onSelect={() => onPick(provider)}
      className="flex items-center gap-2.5 rounded-xl bg-muted/40 px-3 py-2.5 text-sm transition-colors data-selected:bg-muted"
    >
      <AiProviderIcon client={client} providerId={provider.id} name={provider.name} className="size-6 shrink-0" />
      <span className="min-w-0 flex-1 truncate font-medium">{provider.name}</span>
    </CommandItem>
  )

  const localRow = (provider: AiCatalogProvider) => (
    <CommandItem
      key={provider.id}
      value={provider.id}
      keywords={[provider.name, provider.id, 'local', '本机']}
      onSelect={() => onPick(provider)}
      className="flex items-center gap-2.5 rounded-xl bg-muted/35 px-3 py-2 text-sm transition-colors data-selected:bg-muted"
    >
      <AiProviderIcon client={client} providerId={provider.id} name={provider.name} className="size-6 shrink-0" />
      <span className="min-w-0 flex-1 truncate font-medium">{provider.name}</span>
      <span className="shrink-0 rounded-md bg-background/80 px-1.5 py-0.5 text-xs text-muted-foreground">{t('settings:aiLocal')}</span>
    </CommandItem>
  )

  const listRow = (provider: AiCatalogProvider) => (
    <CommandItem
      key={provider.id}
      value={provider.id}
      keywords={[provider.name, provider.id]}
      onSelect={() => onPick(provider)}
      className="py-2 text-sm"
    >
      <AiProviderIcon client={client} providerId={provider.id} name={provider.name} />
      <span className="min-w-0 flex-1 truncate">{provider.name}</span>
    </CommandItem>
  )

  return (
    <Command className="min-h-0 flex-1 rounded-xl bg-transparent ring-1 ring-foreground/10">
      <CommandInput autoFocus placeholder={t('settings:aiSearchProviders')} />
      <CommandList className="max-h-96 px-1.5 pb-1.5">
        {loading && <div className="flex justify-center py-6"><Spinner /></div>}
        {cloudBuiltIns.length > 0 && (
          <CommandGroup
            heading={t('settings:aiFeaturedProviders')}
            className="[&_[cmdk-group-items]]:grid [&_[cmdk-group-items]]:grid-cols-2 [&_[cmdk-group-items]]:gap-1.5"
          >
            {cloudBuiltIns.map(cloudCard)}
          </CommandGroup>
        )}
        {localProviders.length > 0 && (
          <CommandGroup
            heading={
              <span className="inline-flex items-center gap-1.5">
                <HugeiconsIcon icon={ComputerIcon} className="size-3.5" aria-hidden="true" />
                <span>{t('settings:aiLocalProviders')}</span>
              </span>
            }
            className="[&_[cmdk-group-items]]:flex [&_[cmdk-group-items]]:flex-col [&_[cmdk-group-items]]:gap-1"
          >
            {localProviders.map(localRow)}
            <p className="px-2 pt-1 text-[11px] text-muted-foreground">{t('settings:aiLocalHint')}</p>
          </CommandGroup>
        )}
        <CommandGroup heading={t('settings:aiMoreProviders')}>
          {listRow(custom)}
          {others.map(listRow)}
        </CommandGroup>
      </CommandList>
    </Command>
  )
}

function ConnectionForm({ client, state, editing, provider, embedded, onBack, onCancel, onSaved }: {
  client: MailxClient
  state: AiState
  editing: AiConnectionState | null
  provider: AiCatalogProvider
  embedded: boolean
  onBack?: () => void
  onCancel: () => void
  onSaved: (saved: Awaited<ReturnType<MailxClient['aiSaveConnection']>>, verified: boolean) => void
}) {
  useTranslation()
  const isCustom = provider.id === CUSTOM_ID
  const isPresetAdd = editing === null && !isCustom
  const isLocalPreset = isPresetAdd && Boolean(provider.local)
  const proxyAvailable = state.route.kind === 'proxy'
  const [name, setName] = useState(editing?.name ?? (isCustom ? '' : provider.name))
  const [baseUrl, setBaseUrl] = useState(provider.baseUrl)
  const [protocol, setProtocol] = useState<AiProtocol>(provider.protocol)
  const [useProxy, setUseProxy] = useState(editing?.useProxy ?? true)
  const [key, setKey] = useState('')
  const [cleared, setCleared] = useState(false)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const [detailsOpen, setDetailsOpen] = useState(!isPresetAdd)
  const hasKey = editing?.hasKey === true
  const ready = name.trim() !== '' && baseUrl.trim() !== ''
  const protocols: Record<string, string> = {
    openaiCompatible: t('settings:aiProtocolOpenai'),
    anthropic: t('settings:aiProtocolAnthropic'),
  }

  const submit = (verify: boolean) => {
    if (!ready || busy) return
    setBusy(true)
    setFailure(null)
    const typed = key.trim()
    client.aiSaveConnection({
      id: editing?.id ?? null,
      providerId: provider.id,
      name: name.trim(),
      protocol,
      baseUrl: baseUrl.trim(),
      useProxy: proxyAvailable && useProxy,
      apiKey: cleared ? '' : typed === '' ? null : typed,
      verify,
    }).then(
      (saved) => onSaved(saved, verify),
      (error: unknown) => {
        setFailure(errorText(error))
        setBusy(false)
      },
    )
  }

  const onSubmit = (event: FormEvent) => {
    event.preventDefault()
    submit(true)
  }

  const keyField = (
    <Field>
      <FieldLabel htmlFor="ai.key">{t('settings:aiFieldKey')}</FieldLabel>
      <div className="flex items-center gap-2">
        <Input
          id="ai.key"
          type="password"
          autoFocus={!isLocalPreset && isPresetAdd}
          autoComplete="off"
          spellCheck={false}
          value={key}
          disabled={busy || cleared}
          placeholder={cleared ? t('settings:aiKeyWillClear') : hasKey ? t('settings:aiKeySaved') : provider.local ? t('settings:aiKeyPlaceholderLocal') : t('settings:aiKeyPlaceholder')}
          onChange={(event) => setKey(event.target.value)}
        />
        {hasKey && !cleared && key === '' && <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => setCleared(true)}>{t('settings:aiKeyClear')}</Button>}
        {cleared && <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => setCleared(false)}>{t('settings:aiKeyKeep')}</Button>}
      </div>
    </Field>
  )

  const nameAndUrlFields = (
    <>
      <Field>
        <FieldLabel htmlFor="ai.name">{t('settings:aiFieldName')}</FieldLabel>
        <Input id="ai.name" value={name} maxLength={64} autoComplete="off" disabled={busy} onChange={(event) => setName(event.target.value)} />
      </Field>
      <Field>
        <FieldLabel htmlFor="ai.baseUrl">{t('settings:aiFieldUrl')}</FieldLabel>
        <Input id="ai.baseUrl" value={baseUrl} autoComplete="off" spellCheck={false} disabled={busy} placeholder="https://" onChange={(event) => setBaseUrl(event.target.value)} />
      </Field>
    </>
  )

  return (
    <form className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-0.5 py-0.5" onSubmit={onSubmit}>
      {isPresetAdd && (
        <div className="flex items-center gap-3 rounded-xl bg-muted/45 px-3.5 py-2.5">
          <AiProviderIcon client={client} providerId={provider.id} name={name || provider.name} className="size-8 shrink-0" />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <span className="truncate text-sm font-medium">{name || provider.name}</span>
              {provider.local && <span className="rounded-md bg-background/80 px-1.5 py-0.5 text-[11px] text-muted-foreground">{t('settings:aiLocal')}</span>}
            </div>
            <p className="truncate text-xs text-muted-foreground">{hostOf(baseUrl)}</p>
          </div>
        </div>
      )}

      {isLocalPreset ? (
        <p className="rounded-xl bg-muted/35 px-3.5 py-2.5 text-xs leading-relaxed text-muted-foreground">
          {t('settings:aiLocalReadyHint', { host: hostOf(baseUrl) })}
        </p>
      ) : isPresetAdd ? (
        keyField
      ) : (
        <>
          <Field>
            <FieldLabel htmlFor="ai.name">{t('settings:aiFieldName')}</FieldLabel>
            <Input id="ai.name" value={name} maxLength={64} autoComplete="off" disabled={busy} onChange={(event) => setName(event.target.value)} />
          </Field>
          {keyField}
          <Field>
            <FieldLabel htmlFor="ai.baseUrl">{t('settings:aiFieldUrl')}</FieldLabel>
            <Input id="ai.baseUrl" value={baseUrl} autoComplete="off" spellCheck={false} disabled={busy} placeholder="https://" onChange={(event) => setBaseUrl(event.target.value)} />
          </Field>
        </>
      )}

      {isPresetAdd && (
        <Collapsible open={detailsOpen} onOpenChange={setDetailsOpen}>
          <CollapsibleTrigger className="inline-flex items-center gap-1.5 text-xs text-muted-foreground transition-colors hover:text-foreground">
            <HugeiconsIcon
              icon={ArrowDown01Icon}
              strokeWidth={2}
              className={cn('size-3.5 transition-transform duration-150', detailsOpen ? 'rotate-180' : '')}
              aria-hidden="true"
            />
            <span>{t('settings:aiCustomizeEndpoint')}</span>
          </CollapsibleTrigger>
          <CollapsibleContent className="mt-3 flex flex-col gap-3 rounded-xl bg-muted/30 p-3">
            {nameAndUrlFields}
            {isLocalPreset && keyField}
          </CollapsibleContent>
        </Collapsible>
      )}

      {isCustom && (
        <Field>
          <FieldLabel htmlFor="ai.protocol">{t('settings:aiFieldProtocol')}</FieldLabel>
          <Select value={protocol} items={protocols} disabled={busy} onValueChange={(value: string | null) => { if (value === 'openaiCompatible' || value === 'anthropic') setProtocol(value) }}>
            <SelectTrigger id="ai.protocol" className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(protocols).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
        </Field>
      )}

      {proxyAvailable && (
        <Field orientation="horizontal">
          <FieldContent><FieldLabel htmlFor="ai.useProxy">{t('settings:aiUseProxy')}</FieldLabel></FieldContent>
          <Switch id="ai.useProxy" checked={useProxy} disabled={busy} onCheckedChange={setUseProxy} />
        </Field>
      )}

      {failure && <p role="alert" className="text-sm text-destructive">{failure}</p>}

      <div className="mt-auto flex items-center justify-end gap-2 pt-1">
        {onBack && <Button type="button" variant="ghost" className="mr-auto" disabled={busy} onClick={onBack}>{t('settings:aiBack')}</Button>}
        {failure === null && !embedded && <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>{t('settings:aiCancel')}</Button>}
        {failure !== null && <Button type="button" variant="outline" disabled={busy} onClick={() => submit(false)}>{t('settings:aiSaveAnyway')}</Button>}
        <Button type="submit" disabled={!ready || busy}>
          {busy && <Spinner />}
          {busy ? t('settings:aiConnecting') : t('settings:aiConnect')}
        </Button>
      </div>
    </form>
  )
}

/** After a provider is connected, pick the default model (and optionally grant consent in onboarding/quickSetup). */
function ChooseModel({ client, connection, mode, onState, onClose, onComplete }: {
  client: MailxClient
  connection: ModelPickerConnection
  mode: AiConnectMode
  onState: (state: AiState) => void
  onClose: () => void
  onComplete?: (info: AiConnectCompleteInfo) => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const [selected, setSelected] = useState<AiModelRef | null>(() => {
    const first = connection.initialModels?.[0]
    return first ? modelRef(connection.id, first) : null
  })
  const [useForTranslation, setUseForTranslation] = useState(false)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)

  if (mode === 'settings') {
    return (
      <div className="flex min-h-0 flex-1 flex-col gap-3">
        <div className="min-h-0 flex-1 overflow-hidden rounded-lg ring-1 ring-foreground/10">
          <ModelList
            client={client}
            connections={[connection]}
            onPick={(model) => {
              setFailure(null)
              client.aiSetDefaultModel(model).then(
                (next) => {
                  onState(next)
                  if (onComplete) onComplete({ serviceName: connection.name, modelName: model.name })
                  else onClose()
                },
                (error: unknown) => setFailure(errorText(error)),
              )
            }}
          />
        </div>
        {failure && <p role="alert" className="text-sm text-destructive">{failure}</p>}
        <div className="flex justify-end"><Button variant="ghost" onClick={onClose}>{t('settings:aiSkip')}</Button></div>
      </div>
    )
  }

  const finish = async (grantConsent: boolean) => {
    if (!selected || busy) return
    setBusy(true)
    setFailure(null)
    try {
      const nextAi = await client.aiSetDefaultModel(selected)
      onState(nextAi)
      queryClient.setQueryData(aiKeys.state(), nextAi)
      if (grantConsent) {
        const consent = await client.assistantGrantConsent()
        if (useForTranslation) {
          const snapshot = await client.getSettings()
          await client.updateSettings({
            translation: {
              ...snapshot.settings.translation,
              provider: 'ai',
              consentedProvider: 'ai',
              consentedAi: consent,
            },
          })
        }
      }
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: settingsKeys.all }),
        queryClient.invalidateQueries({ queryKey: aiKeys.all }),
      ])
      if (onComplete) {
        onComplete({ serviceName: connection.name, modelName: selected.name })
      } else {
        onClose()
      }
    } catch (error: unknown) {
      setFailure(errorText(error))
      setBusy(false)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="min-h-0 flex-1 overflow-hidden rounded-xl ring-1 ring-foreground/10">
        <ModelList
          client={client}
          connections={[connection]}
          selectedModelId={selected?.modelId ?? null}
          onPick={(model) => {
            setFailure(null)
            setSelected(model)
          }}
        />
      </div>

      <div className="flex flex-col gap-2.5 rounded-xl bg-muted/45 p-3.5">
        <div className="flex items-start gap-2 text-xs leading-relaxed text-muted-foreground">
          <HugeiconsIcon icon={SparklesIcon} className="mt-0.5 size-3.5 shrink-0 text-(--ai-2)" aria-hidden="true" />
          <p>{t('settings:aiConsentInline', { service: connection.name })}</p>
        </div>
        <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
          <Checkbox
            checked={useForTranslation}
            disabled={busy}
            onCheckedChange={(checked) => setUseForTranslation(Boolean(checked))}
          />
          <span>{t('settings:aiUseForTranslation')}</span>
        </label>
      </div>

      {failure && <p role="alert" className="text-sm text-destructive">{failure}</p>}

      <div className="flex flex-wrap items-center justify-end gap-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={!selected || busy}
          onClick={() => void finish(false)}
        >
          {t('settings:aiSaveWithoutConsent')}
        </Button>
        <Button
          type="button"
          disabled={!selected || busy}
          onClick={() => void finish(true)}
        >
          {busy && <Spinner />}
          {mode === 'onboarding' ? t('onboarding:ai.enableAndEnter') : t('settings:aiQuickEnable')}
        </Button>
      </div>
    </div>
  )
}
