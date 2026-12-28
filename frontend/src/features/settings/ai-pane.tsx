import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Delete02Icon, Edit02Icon, RefreshIcon, SlidersHorizontalIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { CommandGroup, CommandItem } from '@/components/ui/command'
import { Delayed } from '@/components/ui/delayed'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import type { AiConnectionState, AiModelRef, AiState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys, settingsKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { AiProviderIcon } from './ai-provider-icon'
import { AiProviderDialog, type AiProviderDialogTab } from './ai-provider-dialog'
import { AiModelParamsDialog } from './ai-provider-models'
import { ThinkingControl } from './thinking-settings'
import { AssistantGroup } from './assistant-group'
import { formatTokens } from './ai-models'
import { useAiCatalog, useAiState } from './ai-queries'
import { ModelList } from './ai-model-picker'
import { formatServiceRouteSummary } from './route-summary'
import type { SettingsSection } from './settings-dialog'
import { SettingsDisclosure, SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateAssistant } from './settings-queries'

type Dialog =
  | { kind: 'add' }
  | { kind: 'edit'; connection: AiConnectionState; tab: AiProviderDialogTab }
type SaveArea = 'providers' | 'model' | 'route'

const hostOf = (baseUrl: string) => {
  try { return new URL(baseUrl).host } catch { return baseUrl }
}

/** `assistantChat` shows the assistant settings only the chat uses (what it may do, custom instructions). The app turns it on. */
export function AiPane({ client, assistantChat = false, onNavigate }: {
  client: MailxClient
  assistantChat?: boolean
  onNavigate?: (section: SettingsSection) => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const settings = useSettings(client)
  const state = useAiState(client)
  const catalog = useAiCatalog(client)
  const [dialog, setDialog] = useState<Dialog | null>(null)
  const [removing, setRemoving] = useState<AiConnectionState | null>(null)
  const [failure, setFailure] = useState<{ area: SaveArea; text: string } | null>(null)
  const [fetchingIds, setFetchingIds] = useState<Record<string, boolean>>({})
  const [fetchErrors, setFetchErrors] = useState<Record<string, string | null>>({})
  const [refreshingCatalog, setRefreshingCatalog] = useState(false)
  const [catalogError, setCatalogError] = useState<string | null>(null)

  const publish = (next: AiState) => queryClient.setQueryData(aiKeys.state(), next)
  const attempt = (area: SaveArea, run: Promise<AiState>) => {
    setFailure(null)
    return run.then(publish, (error: unknown) => setFailure({ area, text: errorText(error) }))
  }

  const fetchProviderModels = async (connection: AiConnectionState) => {
    setFetchingIds((prev) => ({ ...prev, [connection.id]: true }))
    setFetchErrors((prev) => ({ ...prev, [connection.id]: null }))
    try {
      await client.aiListModels(connection.id, 'provider')
      const next = await client.aiState()
      publish(next)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: aiKeys.all }),
        queryClient.invalidateQueries({ queryKey: settingsKeys.all }),
      ])
    } catch (error: unknown) {
      setFetchErrors((prev) => ({ ...prev, [connection.id]: errorText(error) }))
    } finally {
      setFetchingIds((prev) => ({ ...prev, [connection.id]: false }))
    }
  }

  const refreshCatalogNow = async () => {
    setRefreshingCatalog(true)
    setCatalogError(null)
    try {
      const fresh = await client.aiCatalog(true)
      queryClient.setQueryData(aiKeys.catalog(), fresh)
      if (fresh.refreshError) {
        setCatalogError(errorText({ code: fresh.refreshError }))
      }
    } catch (error: unknown) {
      setCatalogError(errorText(error))
    } finally {
      setRefreshingCatalog(false)
    }
  }

  if (state.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (state.isError) return <SettingsLoadError message={t('settings:aiReadFailed')} error={state.error} onRetry={() => void state.refetch()} disabled={state.isFetching} />

  const ai = state.data
  const localIds = new Set(catalog.data?.providers.filter((provider) => provider.local).map((provider) => provider.id))
  const addButton = <Button variant="outline" size="sm" onClick={() => setDialog({ kind: 'add' })}>{t('settings:aiAdd')}</Button>

  return (
    <SettingsPage>
      <SettingsGroup title={t('settings:aiProviders')} anchor="ai.providers">
        {ai.connections.length === 0 ? (
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-muted-foreground">{t('settings:aiEmpty')}</p>
            {addButton}
          </div>
        ) : (
          <>
            <ul className="flex flex-col gap-1.5">
              {ai.connections.map((connection) => {
                const isLocal = localIds.has(connection.providerId)
                const isFetching = Boolean(fetchingIds[connection.id])
                const customCount = connection.models?.length ?? 0
                const headerCount = connection.headerNames?.length ?? 0
                const details: string[] = [hostOf(connection.baseUrl)]
                if (connection.cachedModelCount !== undefined) {
                  details.push(t('settings:aiProviderCachedShort', { count: connection.cachedModelCount }))
                }
                if (customCount > 0) {
                  details.push(t('settings:aiModelsCustomCount', { count: customCount }))
                }
                if (headerCount > 0) {
                  details.push(t('settings:aiHeadersCount', { count: headerCount }))
                }
                return (
                  <li key={connection.id} className="flex flex-col gap-1 rounded-xl bg-muted/25 px-3 py-2">
                    <div className="flex items-center gap-3">
                      <AiProviderIcon client={client} providerId={connection.providerId} name={connection.name} />
                      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate text-sm font-medium">{connection.name}</span>
                          <span className="shrink-0 rounded bg-background/80 px-1.5 py-0.5 text-[10px] text-muted-foreground">
                            {isLocal
                              ? t('settings:aiLocal')
                              : connection.protocol === 'anthropic'
                                ? 'Anthropic'
                                : 'OpenAI'}
                          </span>
                          {!connection.hasKey && !isLocal && (
                            <span className="shrink-0 text-xs text-muted-foreground">{t('settings:aiNoKey')}</span>
                          )}
                        </div>
                        <span className="truncate text-xs text-muted-foreground select-text">{details.join(' · ')}</span>
                      </div>
                      <div className="flex shrink-0 items-center gap-0.5">
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          disabled={isFetching}
                          aria-label={t('settings:aiFetchModelsFor', { name: connection.name })}
                          onClick={() => void fetchProviderModels(connection)}
                        >
                          <HugeiconsIcon
                            icon={RefreshIcon}
                            strokeWidth={2}
                            className={cn('size-4', isFetching && 'animate-spin')}
                          />
                        </Button>
                        <Button
                          variant="ghost"
                          size="xs"
                          aria-label={t('settings:aiManageModelsFor', { name: connection.name })}
                          onClick={() => setDialog({ kind: 'edit', connection, tab: 'models' })}
                        >
                          {t('settings:aiTabModelsShort')}
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t('settings:aiEdit', { name: connection.name })}
                          onClick={() => setDialog({ kind: 'edit', connection, tab: 'connection' })}
                        >
                          <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t('settings:aiRemove', { name: connection.name })}
                          onClick={() => setRemoving(connection)}
                        >
                          <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
                        </Button>
                      </div>
                    </div>
                    {fetchErrors[connection.id] && (
                      <p role="alert" className="pl-9 text-xs text-destructive">{fetchErrors[connection.id]}</p>
                    )}
                  </li>
                )
              })}
            </ul>
            <div>{addButton}</div>
          </>
        )}
        {failure?.area === 'providers' && <ErrorNotice message={t('settings:saveFailedTitle')} detail={failure.text} />}
      </SettingsGroup>

      <ModelsAndThinkingGroup
        client={client}
        ai={ai}
        onState={publish}
        onPickDefault={(model) => attempt('model', client.aiSetDefaultModel(model))}
        onPickTranslation={(model) => attempt('model', client.aiSetTranslationModel(model))}
        saveFailure={failure?.area === 'model' ? failure.text : null}
      />

      <AssistantGroup client={client} ai={ai} chat={assistantChat} />

      <SettingsDisclosure
        title={t('settings:aiAdvanced')}
        summary={formatServiceRouteSummary(ai.route, settings.data?.settings.network.route)}
        anchor="ai.advanced"
        childAnchors={['ai.route', 'ai.catalog']}
      >
        <SettingsRow
          label={t('settings:translationNetwork')}
          description={formatServiceRouteSummary(ai.route, settings.data?.settings.network.route)}
          anchor="ai.route"
        >
          {onNavigate && (
            <Button variant="outline" size="sm" onClick={() => onNavigate('network')}>
              {t('settings:networkOpenInNetwork')}
            </Button>
          )}
        </SettingsRow>
        <SettingsRow
          label={t('settings:aiCatalogLabel')}
          anchor="ai.catalog"
          description={catalog.data?.updatedAt
            ? t('settings:aiCatalogUpdated', { time: new Date(catalog.data.updatedAt).toLocaleString() })
            : t('settings:aiCatalogNotCached')}
        >
          <div className="flex flex-col items-end gap-1">
            <Button variant="outline" size="sm" disabled={refreshingCatalog} onClick={() => void refreshCatalogNow()}>
              {refreshingCatalog && <Spinner />}
              {refreshingCatalog ? t('settings:aiCatalogRefreshing') : t('settings:aiCatalogRefresh')}
            </Button>
            {catalogError && <span role="alert" className="max-w-64 text-right text-xs text-destructive">{catalogError}</span>}
          </div>
        </SettingsRow>
        {failure?.area === 'route' && <ErrorNotice message={t('settings:saveFailedTitle')} detail={failure.text} />}
      </SettingsDisclosure>

      {dialog && (
        <AiProviderDialog
          client={client}
          state={ai}
          editing={dialog.kind === 'edit' ? dialog.connection : null}
          initialTab={dialog.kind === 'edit' ? dialog.tab : 'connection'}
          onState={publish}
          onClose={() => setDialog(null)}
        />
      )}

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('settings:aiRemoveTitle', { name: removing?.name })}</AlertDialogTitle>
            <AlertDialogDescription>{t('settings:aiRemoveBody')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('settings:aiCancel')}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (removing) void attempt('providers', client.aiRemoveConnection(removing.id))
                setRemoving(null)
              }}
            >
              {t('settings:aiRemoveConfirm')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}

type TestState = { kind: 'idle' } | { kind: 'running' } | { kind: 'works'; seconds: string } | { kind: 'failed'; reason: string }

function ModelsAndThinkingGroup({
  client,
  ai,
  onState,
  onPickDefault,
  onPickTranslation,
  saveFailure,
}: {
  client: MailxClient
  ai: AiState
  onState: (state: AiState) => void
  onPickDefault: (model: NonNullable<AiState['defaultModel']>) => Promise<unknown>
  onPickTranslation: (model: AiModelRef | null) => Promise<unknown>
  saveFailure: string | null
}) {
  useTranslation()
  const settings = useSettings(client)
  const updateAssistant = useUpdateAssistant(client)
  const [editingParams, setEditingParams] = useState<{ connectionId: string; model: AiModelRef } | null>(null)
  const assistant = settings.data?.settings.assistant
  const connected = ai.connections.length > 0
  const assistantOff = assistant ? !assistant.enabled : false
  const editingConnection = editingParams
    ? ai.connections.find((entry) => entry.id === editingParams.connectionId) ?? null
    : null
  const openModelParams = (connectionId: string, model: AiModelRef) => setEditingParams({ connectionId, model })

  const followDefault = ai.defaultModel
    ? t('settings:assistantModelFollow', { name: ai.defaultModel.name })
    : t('settings:assistantModelFollowBare')

  const chatBase = assistant?.model ?? ai.defaultModel
  const followChat = chatBase
    ? t('settings:summaryModelFollow', { name: chatBase.name })
    : t('settings:summaryModelFollowBare')

  const followTranslation = ai.defaultModel
    ? t('settings:translationModelFollow', { name: ai.defaultModel.name })
    : t('settings:translationModelFollowBare')

  return (
    <SettingsGroup title={t('settings:aiModelsAndThinking')} anchor="ai.modelsThinking">
      <DefaultModelRow client={client} ai={ai} onPick={onPickDefault} onEditParams={openModelParams} />

      {connected && (
        <div className="flex flex-col gap-3 rounded-xl bg-muted/25 p-3">
          <div className="flex items-center justify-between text-xs font-medium text-muted-foreground">
            <span>{t('settings:aiModulesHeading')}</span>
          </div>

          <div className="flex flex-col gap-3">
          <ModuleModelThinkingRow
            anchor="ai.assistantModel"
            id="assistant.model"
            thinkingId="thinking-assistant"
            label={t('settings:assistantModel')}
            description={t('settings:assistantModelDescription')}
            thinkingLabel={t('settings:thinkingAssistant')}
            purpose="assistant"
            client={client}
            ai={ai}
            chosen={assistant?.model ?? null}
            fallbackLabel={followDefault}
            fallbackTitle={(assistant?.model ?? ai.defaultModel)?.modelId}
            disabled={assistantOff || !connected}
            onPick={(model) => updateAssistant.mutate({ model })}
            onEditParams={openModelParams}
          />

          <ModuleModelThinkingRow
            anchor="ai.summaryModel"
            id="assistant.summaryModel"
            thinkingId="thinking-summary"
            label={t('settings:summaryModel')}
            description={t('settings:summaryModelDescription')}
            thinkingLabel={t('settings:thinkingSummary')}
            purpose="summary"
            client={client}
            ai={ai}
            chosen={assistant?.summaryModel ?? null}
            fallbackLabel={followChat}
            fallbackTitle={(assistant?.summaryModel ?? chatBase)?.modelId}
            disabled={assistantOff || !connected}
            onPick={(summaryModel) => updateAssistant.mutate({ summaryModel: summaryModel ?? undefined })}
            onEditParams={openModelParams}
          />

          <ModuleModelThinkingRow
            anchor="ai.translationModel"
            id="ai.translationModel"
            thinkingId="thinking-translation"
            label={t('settings:aiTranslationModel')}
            description={t('settings:translationModelDescription')}
            thinkingLabel={t('settings:thinkingTranslation')}
            purpose="translation"
            client={client}
            ai={ai}
            chosen={ai.translationModel}
            fallbackLabel={followTranslation}
            fallbackTitle={(ai.translationModel ?? ai.defaultModel)?.modelId}
            disabled={!connected}
            onPick={(model) => void onPickTranslation(model)}
            onEditParams={openModelParams}
          />
          </div>
        </div>
      )}

      <SettingsSaveError update={updateAssistant} fields={['model', 'summaryModel']} />
      {saveFailure && <ErrorNotice message={t('settings:saveFailedTitle')} detail={saveFailure} />}
      {editingParams && editingConnection && (
        <AiModelParamsDialog
          client={client}
          connection={editingConnection}
          modelRef={editingParams.model}
          onState={onState}
          onClose={() => setEditingParams(null)}
        />
      )}
    </SettingsGroup>
  )
}

function DefaultModelRow({ client, ai, onPick, onEditParams }: {
  client: MailxClient
  ai: AiState
  onPick: (model: NonNullable<AiState['defaultModel']>) => Promise<unknown>
  onEditParams: (connectionId: string, model: AiModelRef) => void
}) {
  useTranslation()
  const [open, setOpen] = useState(false)
  const [test, setTest] = useState<TestState>({ kind: 'idle' })
  const current = ai.defaultModel
  const currentConnection = ai.connections.find((connection) => connection.id === current?.connectionId)
  const samplingHints = [
    current?.temperature !== undefined ? t('settings:aiTemperatureHint', { value: current.temperature }) : null,
    current?.topP !== undefined ? t('settings:aiTopPHint', { value: current.topP }) : null,
  ].filter((entry): entry is string => entry !== null)
  const run = () => {
    if (!current) return
    setTest({ kind: 'running' })
    client.aiTest(current.connectionId, current.modelId).then(
      ({ latencyMs }) => setTest({ kind: 'works', seconds: (latencyMs / 1000).toFixed(1) }),
      (error: unknown) => setTest({ kind: 'failed', reason: errorText(error) }),
    )
  }
  const none = ai.connections.length === 0
  return (
    <SettingsRow
      label={t('settings:aiDefaultModel')}
      htmlFor="ai.model"
      anchor="ai.defaultModel"
      description={none ? t('settings:aiModelNeedsProvider') : t('settings:aiDefaultModelDescription')}
      stack
    >
      <div className="flex w-full min-w-0 flex-col items-start gap-1.5">
        <div className="flex w-full min-w-0 flex-wrap items-center gap-1.5">
          <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger
              render={
                <Button
                  id="ai.model"
                  role="combobox"
                  aria-label={t('settings:aiDefaultModel')}
                  aria-expanded={open}
                  variant="outline"
                  className="min-w-0 flex-1 justify-between font-normal sm:max-w-72"
                  disabled={none}
                />
              }
            >
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="truncate" title={current?.modelId}>
                  {current ? current.name : t('settings:aiModelPlaceholder')}
                </span>
                {current?.contextLength != null && (
                  <span className="shrink-0 text-[11px] text-muted-foreground">
                    {formatTokens(current.contextLength)}
                  </span>
                )}
              </span>
              <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
            </PopoverTrigger>
            <PopoverContent align="end" className="max-h-(--available-height) w-80 max-w-(--available-width) gap-0 overflow-hidden p-0">
              <ModelList
                client={client}
                connections={ai.connections}
                selectedModelId={current?.modelId ?? null}
                onPick={(model) => {
                  setOpen(false)
                  setTest({ kind: 'idle' })
                  void onPick(model)
                }}
              />
            </PopoverContent>
          </Popover>
          <Button
            type="button"
            variant="outline"
            size="icon"
            disabled={!current || !currentConnection}
            aria-label={current ? t('settings:aiEditModelParamsNamed', { name: current.name }) : t('settings:aiEditModelTitle')}
            title={t('settings:aiEditModelTitle')}
            onClick={() => { if (current && currentConnection) onEditParams(currentConnection.id, current) }}
          >
            <HugeiconsIcon icon={SlidersHorizontalIcon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
          </Button>
          <Button variant="outline" size="sm" disabled={!current || !currentConnection || test.kind === 'running'} onClick={run}>
            {test.kind === 'running' ? t('settings:aiTestRunning') : t('settings:aiTest')}
          </Button>
        </div>
        {samplingHints.length > 0 && (
          <span className="text-[11px] text-muted-foreground tabular-nums">{samplingHints.join(' · ')}</span>
        )}
        {test.kind === 'works' && <span role="status" className="text-xs text-muted-foreground">{t('settings:aiTestWorks', { seconds: test.seconds })}</span>}
        {test.kind === 'failed' && <span role="alert" className="max-w-full text-left text-xs text-destructive">{test.reason}</span>}
      </div>
    </SettingsRow>
  )
}

function ModuleModelThinkingRow({
  anchor,
  id,
  thinkingId,
  label,
  description,
  thinkingLabel,
  purpose,
  client,
  ai,
  chosen,
  fallbackLabel,
  fallbackTitle,
  disabled,
  onPick,
  onEditParams,
}: {
  anchor?: string
  id: string
  thinkingId: string
  label: string
  description: string
  thinkingLabel: string
  purpose: 'assistant' | 'summary' | 'translation'
  client: MailxClient
  ai: AiState
  chosen: AiModelRef | null
  fallbackLabel: string
  fallbackTitle?: string
  disabled: boolean
  onPick: (model: AiModelRef | null) => void
  onEditParams: (connectionId: string, model: AiModelRef) => void
}) {
  const [open, setOpen] = useState(false)
  const chosenConnection = chosen ? ai.connections.find((entry) => entry.id === chosen.connectionId) ?? null : null
  const samplingHints = [
    chosen?.temperature !== undefined ? t('settings:aiTemperatureHint', { value: chosen.temperature }) : null,
    chosen?.topP !== undefined ? t('settings:aiTopPHint', { value: chosen.topP }) : null,
  ].filter((entry): entry is string => entry !== null)
  const choose = (model: AiModelRef | null) => {
    setOpen(false)
    onPick(model)
  }
  return (
    <div data-settings-anchor={anchor} className="flex flex-col gap-2 border-t border-border/50 pt-3 first:border-t-0 first:pt-0">
      <div className="min-w-0">
        <label htmlFor={id} className="block text-sm font-medium">{label}</label>
        <p className="text-xs text-muted-foreground">{description}</p>
      </div>
      <div className="flex flex-col gap-1">
        <div className="grid grid-cols-1 gap-2 @sm/field-group:grid-cols-[minmax(0,1fr)_auto] @sm/field-group:items-start">
          <div className="flex min-w-0 items-center gap-1.5">
            <Popover open={open} onOpenChange={setOpen}>
              <PopoverTrigger
                render={
                  <Button
                    id={id}
                    role="combobox"
                    aria-label={label}
                    aria-expanded={open}
                    variant="outline"
                    className="w-full min-w-0 flex-1 justify-between font-normal"
                    disabled={disabled}
                  />
                }
              >
                <span className="flex min-w-0 items-center gap-1.5">
                  <span className="truncate" title={fallbackTitle}>
                    {chosen ? chosen.name : fallbackLabel}
                  </span>
                  {chosen?.contextLength != null && (
                    <span className="shrink-0 text-[11px] text-muted-foreground">
                      {formatTokens(chosen.contextLength)}
                    </span>
                  )}
                </span>
                <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
              </PopoverTrigger>
              <PopoverContent align="end" className="max-h-(--available-height) w-80 max-w-(--available-width) gap-0 overflow-hidden p-0">
                <ModelList
                  client={client}
                  connections={ai.connections}
                  selectedModelId={chosen?.modelId ?? null}
                  onPick={choose}
                  leading={
                    <CommandGroup>
                      <CommandItem value="follow-default" onSelect={() => choose(null)}>{fallbackLabel}</CommandItem>
                    </CommandGroup>
                  }
                />
              </PopoverContent>
            </Popover>
            {chosen && chosenConnection && (
              <Button
                type="button"
                variant="outline"
                size="icon"
                className="shrink-0"
                disabled={disabled}
                aria-label={t('settings:aiEditModelParamsNamed', { name: `${label} · ${chosen.name}` })}
                title={t('settings:aiEditModelTitle')}
                onClick={() => onEditParams(chosenConnection.id, chosen)}
              >
                <HugeiconsIcon icon={SlidersHorizontalIcon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
              </Button>
            )}
          </div>
          <div className="flex items-start justify-start @sm/field-group:justify-end">
            <ThinkingControl
              id={thinkingId}
              ariaLabel={thinkingLabel}
              purpose={purpose}
              ai={ai}
              client={client}
              disabled={disabled}
            />
          </div>
        </div>
        {samplingHints.length > 0 && (
          <span className="text-[11px] text-muted-foreground tabular-nums">{samplingHints.join(' · ')}</span>
        )}
      </div>
    </div>
  )
}
