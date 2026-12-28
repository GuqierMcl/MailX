import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { CommandGroup, CommandItem } from '@/components/ui/command'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import type { AiModelRef, AiState, DefaultNetworkRoute, TranslationComparisonLayout, TranslationComparisonStyle, TranslationKeyState, TranslationProviderId, TranslationSettings } from '@/generated/accounts'
import { AI_PROVIDER, COMMON_LANGUAGES, KEYED_PROVIDERS, KEYLESS_PROVIDERS, languageName, nativeLanguageName, needsKey, TRANSLATION_PROVIDER_NAMES, TRANSLATION_TARGETS } from '@/features/mail/translation/languages'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { aiKeys, translationKeys } from '@/lib/query-client'
import { ModelList } from './ai-model-picker'
import { translationTarget, useAiState } from './ai-queries'
import { TranslationThinkingRow } from './thinking-settings'
import { StoredSecretRow } from './proxy-rows'
import { formatServiceRouteSummary } from './route-summary'
import type { SettingsSection } from './settings-dialog'
import { SettingsDisclosure, SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateTranslation } from './settings-queries'

/** What the core accepts for the Microsoft resource region. */
const REGION = /^[a-z0-9-]{0,40}$/
const NONE = '__none__'
const AUTO = 'auto'

type Update = ReturnType<typeof useUpdateTranslation>

export function TranslationPane({ client, onNavigate }: { client: MailxClient; onNavigate?: (section: SettingsSection) => void }) {
  useTranslation()
  const settings = useSettings(client)
  const update = useUpdateTranslation(client)
  if (settings.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />
  const translation = settings.data.settings.translation
  const defaultNetworkRoute = settings.data.settings.network.route
  return <SettingsPage>
    <ServiceGroup client={client} translation={translation} update={update} onNavigate={onNavigate} />
    <TranslateGroup translation={translation} update={update} />
    <ForeignGroup translation={translation} update={update} />
    <SavedGroup client={client} />
    {/* A model is reached through its AI connection, with that connection's key and route. */}
    {translation.provider !== AI_PROVIDER && <AdvancedGroup translation={translation} defaultRoute={defaultNetworkRoute} onNavigate={onNavigate} />}
  </SettingsPage>
}

function ServiceGroup({ client, translation, update, onNavigate }: { client: MailxClient; translation: TranslationSettings; update: Update; onNavigate?: (section: SettingsSection) => void }) {
  useTranslation()
  const ai = useAiState(client, translation.provider === AI_PROVIDER)
  const keys = useQuery({ queryKey: translationKeys.keys(), queryFn: () => client.translationKeys() })
  const { provider } = translation
  const usesAi = provider === AI_PROVIDER
  const configured = usesAi ? translationTarget(ai.data) !== null : provider !== null && Boolean(keys.data?.some((key) => key.provider === provider && key.configured))
  const keyless = provider !== null && !needsKey(provider)
  const services: Record<string, string> = { [NONE]: t('settings:translationServiceNone'), ...TRANSLATION_PROVIDER_NAMES }
  const option = (value: string) => <SelectItem key={value} value={value}>{services[value]}</SelectItem>
  const description = provider === 'microsoftFree' ? t('settings:translationFreeMicrosoft')
    : provider === 'googleFree' ? t('settings:translationFreeGoogle') : t('settings:translationServiceDescription')
  return <SettingsGroup title={t('settings:translationService')}>
    <SettingsRow label={t('settings:translationServiceLabel')} htmlFor="translation.provider" description={description} anchor="translation.provider">
      <Select value={provider ?? NONE} items={services}
        onValueChange={(value: string | null) => value && update.mutate({ provider: value === NONE ? null : value as TranslationProviderId })}>
        <SelectTrigger id="translation.provider" className="w-56"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectGroup>
            <SelectLabel>{t('settings:translationGroupNoSetup')}</SelectLabel>
            {KEYLESS_PROVIDERS.map(option)}
          </SelectGroup>
          <SelectGroup>
            <SelectLabel>{t('settings:translationGroupOwnKey')}</SelectLabel>
            {KEYED_PROVIDERS.map(option)}
          </SelectGroup>
          <SelectGroup>
            <SelectLabel>{t('settings:translationGroupAi')}</SelectLabel>
            {option(AI_PROVIDER)}
          </SelectGroup>
          <SelectGroup>{option(NONE)}</SelectGroup>
        </SelectContent>
      </Select>
    </SettingsRow>
    {usesAi && ai.data && <>
      <ModelRow client={client} ai={ai.data} onNavigate={onNavigate} />
      {translationTarget(ai.data) && <TranslationThinkingRow client={client} ai={ai.data} />}
    </>}
    {provider && !keyless && <>
      <KeyRow key={provider} client={client} provider={provider} configured={configured} />
      {provider === 'microsoft' && <RegionRow region={translation.microsoftRegion} update={update} />}
    </>}
    {provider && <TestRow key={`${provider}:${configured}`} client={client} configured={keyless || configured} keyless={keyless} />}
    <SettingsSaveError update={update} fields={['provider', 'microsoftRegion']} />
  </SettingsGroup>
}

/** Which model translates: the AI settings' own choice for translation, or whatever the default model is. */
function ModelRow({ client, ai, onNavigate }: { client: MailxClient; ai: AiState; onNavigate?: (section: SettingsSection) => void }) {
  useTranslation()
  const queryClient = useQueryClient()
  const [open, setOpen] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const resolved = translationTarget(ai)
  const choose = (model: AiModelRef | null) => {
    setOpen(false)
    setFailure(null)
    client.aiSetTranslationModel(model).then(
      (next) => queryClient.setQueryData(aiKeys.state(), next),
      (error: unknown) => setFailure(errorText(error)),
    )
  }
  const follow = ai.defaultModel ? t('settings:translationModelFollow', { name: ai.defaultModel.name }) : t('settings:translationModelFollowBare')
  const chosen = ai.translationModel
  const connected = ai.connections.length > 0
  return <SettingsRow label={t('settings:translationModel')} htmlFor="translation.model" anchor="translation.model"
    description={resolved ? t('settings:translationModelDescription') : t('settings:translationModelNeedsSetup')}>
    <div className="flex flex-col items-end gap-1.5">
      <div className="flex items-center gap-2">
        {connected && <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger render={<Button id="translation.model" role="combobox" aria-label={t('settings:translationModel')} aria-expanded={open} variant="outline" className="w-56 justify-between font-normal" />}>
            <span className="truncate" title={resolved?.model.modelId}>{chosen ? chosen.name : follow}</span>
            <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
          </PopoverTrigger>
          <PopoverContent align="end" className="max-h-(--available-height) w-80 max-w-(--available-width) gap-0 overflow-hidden p-0">
            <ModelList client={client} connections={ai.connections} onPick={choose} leading={
              <CommandGroup>
                <CommandItem value="follow-default" onSelect={() => choose(null)}>{follow}</CommandItem>
              </CommandGroup>
            } />
          </PopoverContent>
        </Popover>}
        {!resolved && <Button variant="outline" size="sm" onClick={() => onNavigate?.('ai')}>{t('settings:translationOpenAi')}</Button>}
      </div>
      {failure && <span role="alert" className="max-w-72 text-right text-xs text-destructive">{failure}</span>}
    </div>
  </SettingsRow>
}

/** The key is typed once and kept by the app; it is never read back, so a saved key shows only that it exists. */
function KeyRow({ client, provider, configured }: { client: MailxClient; provider: TranslationProviderId; configured: boolean }) {
  useTranslation()
  const queryClient = useQueryClient()
  const publish = (states: TranslationKeyState[]) => queryClient.setQueryData(translationKeys.keys(), states)
  return <StoredSecretRow id="translation.key" label={t('settings:translationKey')} description={t('settings:translationKeyDescription')} anchor="translation.key"
    placeholder={t('settings:translationKeyPlaceholder')} configured={configured} trim
    onSave={(value) => client.setTranslationKey(provider, value).then(publish)} onRemove={() => client.removeTranslationKey(provider).then(publish)} />
}

function RegionRow({ region, update }: { region: string; update: Update }) {
  useTranslation()
  const [value, setValue] = useState(region)
  const valid = REGION.test(value)
  const commit = () => { if (valid && value !== region) update.mutate({ microsoftRegion: value }) }
  return <SettingsRow label={t('settings:translationRegion')} htmlFor="translation.region" description={t('settings:translationRegionDescription')} anchor="translation.region">
    <div className="flex flex-col items-end gap-1">
      <Input id="translation.region" className="w-48" value={value} placeholder="eastasia" autoComplete="off" spellCheck={false} aria-invalid={!valid || undefined}
        onChange={(event) => setValue(event.target.value)} onBlur={commit} />
      {!valid && <p role="alert" className="max-w-56 text-right text-xs text-destructive">{t('settings:translationRegionInvalid')}</p>}
    </div>
  </SettingsRow>
}

type TestState = { kind: 'idle' } | { kind: 'running' } | { kind: 'works'; sample: string } | { kind: 'failed'; reason: string }

function TestRow({ client, configured, keyless }: { client: MailxClient; configured: boolean; keyless: boolean }) {
  useTranslation()
  const [state, setState] = useState<TestState>({ kind: 'idle' })
  const run = () => {
    setState({ kind: 'running' })
    client.testTranslation().then(
      ({ translated }) => setState({ kind: 'works', sample: translated }),
      (error: unknown) => setState({ kind: 'failed', reason: errorText(error) }),
    )
  }
  return <SettingsRow label={t('settings:translationTest')} description={keyless ? t('settings:translationTestDescriptionFree') : t('settings:translationTestDescription')} anchor="translation.test">
    {state.kind === 'works' && <span role="status" className="max-w-56 truncate text-xs text-muted-foreground" title={state.sample}>{t('settings:translationTestWorks', { sample: state.sample })}</span>}
    {state.kind === 'failed' && <span role="alert" className="max-w-56 text-right text-xs text-destructive">{state.reason}</span>}
    <Button variant="outline" size="sm" disabled={!configured || state.kind === 'running'} onClick={run}>
      {state.kind === 'running' ? t('settings:translationTestRunning') : t('settings:translationTestRun')}
    </Button>
  </SettingsRow>
}

/** Shows the active translation route while keeping detailed editing unified in Settings -> Network. */
function AdvancedGroup({ translation, defaultRoute, onNavigate }: {
  translation: TranslationSettings
  defaultRoute: DefaultNetworkRoute
  onNavigate?: (section: SettingsSection) => void
}) {
  useTranslation()
  const summary = formatServiceRouteSummary(translation.route, defaultRoute)
  return <SettingsDisclosure title={t('settings:translationAdvanced')} summary={summary} childAnchors={['translation.network']}>
    <SettingsRow label={t('settings:translationNetwork')} description={summary} anchor="translation.network">
      {onNavigate && (
        <Button variant="outline" size="sm" onClick={() => onNavigate('network')}>
          {t('settings:networkOpenInNetwork')}
        </Button>
      )}
    </SettingsRow>
  </SettingsDisclosure>
}

function TranslateGroup({ translation, update }: { translation: TranslationSettings; update: Update }) {
  useTranslation()
  const targets: Record<string, string> = { [AUTO]: t('settings:translationTargetFollow'), ...Object.fromEntries(TRANSLATION_TARGETS.map((code) => [code, nativeLanguageName(code)])) }
  const value = translation.targetLanguage in targets ? translation.targetLanguage : AUTO
  const layouts: Record<TranslationComparisonLayout, string> = {
    inline: t('settings:translationComparisonLayoutInline'),
    stacked: t('settings:translationComparisonLayoutStacked'),
  }
  const styles: Record<TranslationComparisonStyle, string> = {
    quote: t('settings:translationComparisonStyleQuote'),
    dashed: t('settings:translationComparisonStyleDashed'),
    tint: t('settings:translationComparisonStyleTint'),
    plain: t('settings:translationComparisonStylePlain'),
  }
  const previewStyleClass: Record<TranslationComparisonStyle, string> = {
    quote: 'border-l-2 border-primary/55 pl-2',
    dashed: 'underline decoration-primary/45 decoration-dashed decoration-1 underline-offset-4',
    tint: 'rounded bg-primary/[0.07] px-2 py-0.5',
    plain: 'opacity-85',
  }
  return <SettingsGroup title={t('settings:translationGroupTranslate')}>
    <SettingsRow label={t('settings:translationTarget')} htmlFor="translation.target" anchor="translation.target">
      <Select value={value} items={targets} onValueChange={(next: string | null) => next && update.mutate({ targetLanguage: next })}>
        <SelectTrigger id="translation.target" className="w-56"><SelectValue /></SelectTrigger>
        <SelectContent className="max-h-72">{Object.entries(targets).map(([code, label]) => <SelectItem key={code} value={code}>{label}</SelectItem>)}</SelectContent>
      </Select>
    </SettingsRow>
    <SettingsRow label={t('settings:translationQuotes')} htmlFor="translation.quotes" anchor="translation.quotes">
      <Switch id="translation.quotes" checked={translation.includeQuotes} onCheckedChange={(includeQuotes) => update.mutate({ includeQuotes })} />
    </SettingsRow>
    <SettingsRow label={t('settings:translationComparisonLayout')} description={t('settings:translationComparisonLayoutDescription')} htmlFor="translation.comparisonLayout" anchor="translation.comparisonLayout">
      <Select
        value={translation.comparisonLayout}
        items={layouts}
        onValueChange={(next: string | null) => next && update.mutate({ comparisonLayout: next as TranslationComparisonLayout })}
      >
        <SelectTrigger id="translation.comparisonLayout" className="w-56"><SelectValue /></SelectTrigger>
        <SelectContent>
          {(Object.entries(layouts) as [TranslationComparisonLayout, string][]).map(([code, label]) => (
            <SelectItem key={code} value={code}>{label}</SelectItem>
          ))}
        </SelectContent>
      </Select>
    </SettingsRow>
    <SettingsRow label={t('settings:translationComparisonStyle')} description={t('settings:translationComparisonStyleDescription')} htmlFor="translation.comparisonStyle" anchor="translation.comparisonStyle">
      <Select
        value={translation.comparisonStyle}
        items={styles}
        onValueChange={(next: string | null) => next && update.mutate({ comparisonStyle: next as TranslationComparisonStyle })}
      >
        <SelectTrigger id="translation.comparisonStyle" className="w-56"><SelectValue /></SelectTrigger>
        <SelectContent>
          {(Object.entries(styles) as [TranslationComparisonStyle, string][]).map(([code, label]) => (
            <SelectItem key={code} value={code}>{label}</SelectItem>
          ))}
        </SelectContent>
      </Select>
    </SettingsRow>
    <div
      data-testid="translation-style-preview"
      data-style={translation.comparisonStyle}
      className="rounded-lg bg-muted/40 px-3.5 py-2.5 text-xs leading-relaxed text-foreground/90"
    >
      <p>{t('settings:translationStylePreviewOriginal')}</p>
      <p className="mt-1">
        <span className={cn(translation.comparisonStyle !== 'dashed' && 'block', previewStyleClass[translation.comparisonStyle])}>
          {t('settings:translationStylePreviewTranslated')}
        </span>
      </p>
    </div>
    <SettingsSaveError update={update} fields={['targetLanguage', 'includeQuotes', 'comparisonLayout', 'comparisonStyle']} />
  </SettingsGroup>
}

function ForeignGroup({ translation, update }: { translation: TranslationSettings; update: Update }) {
  useTranslation()
  const { neverSuggest, alwaysTranslate } = translation
  // A language is in at most one list: adding it to one takes it out of the other.
  const edit = (list: 'neverSuggest' | 'alwaysTranslate', code: string, add: boolean) => {
    const other = list === 'neverSuggest' ? 'alwaysTranslate' : 'neverSuggest'
    const mine = translation[list].filter((entry) => entry !== code)
    update.mutate({ [list]: add ? [...mine, code] : mine, [other]: translation[other].filter((entry) => entry !== code) })
  }
  return <SettingsGroup title={t('settings:translationGroupForeign')}>
    <SettingsRow label={t('settings:translationSuggest')} htmlFor="translation.suggest" description={t('settings:translationSuggestDescription')} anchor="translation.suggest">
      <Switch id="translation.suggest" checked={translation.suggest} onCheckedChange={(suggest) => update.mutate({ suggest })} />
    </SettingsRow>
    <LanguageList id="translation.never" label={t('settings:translationNever')} description={t('settings:translationNeverDescription')} anchor="translation.never"
      codes={neverSuggest} taken={alwaysTranslate} onChange={(code, add) => edit('neverSuggest', code, add)} />
    <LanguageList id="translation.always" label={t('settings:translationAlways')} description={t('settings:translationAlwaysDescription')} anchor="translation.always"
      codes={alwaysTranslate} taken={neverSuggest} onChange={(code, add) => edit('alwaysTranslate', code, add)} />
    <SettingsSaveError update={update} fields={['suggest', 'neverSuggest', 'alwaysTranslate']} />
  </SettingsGroup>
}

function LanguageList({ id, label, description, codes, taken, onChange, anchor }: {
  id: string; label: string; description: string; codes: string[]; taken: string[]; onChange: (code: string, add: boolean) => void; anchor?: string
}) {
  useTranslation()
  const choices = COMMON_LANGUAGES.filter((code) => !codes.includes(code) && !taken.includes(code))
  const items = Object.fromEntries(choices.map((code) => [code, languageName(code)]))
  return <SettingsRow label={label} description={description} anchor={anchor}>
    <div className="flex max-w-72 flex-wrap items-center gap-1.5 @md/field-group:justify-end">
      {codes.map((code) => (
        <span key={code} className="inline-flex h-6 items-center gap-0.5 rounded-md bg-muted pl-2 text-xs">
          {languageName(code)}
          <Button type="button" variant="ghost" size="icon-xs" className="size-5" aria-label={t('settings:translationRemoveLanguage', { language: languageName(code) })}
            onClick={() => onChange(code, false)}>×</Button>
        </span>
      ))}
      {choices.length > 0 && (
        <Select value={null} items={items} onValueChange={(code: string | null) => code && onChange(code, true)}>
          <SelectTrigger aria-label={`${label}：${t('settings:translationAddLanguage')}`} id={id} size="sm" className="w-36"><SelectValue placeholder={t('settings:translationAddLanguage')} /></SelectTrigger>
          <SelectContent className="max-h-72">{choices.map((code) => <SelectItem key={code} value={code}>{items[code]}</SelectItem>)}</SelectContent>
        </Select>
      )}
    </div>
  </SettingsRow>
}

function SavedGroup({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  const stats = useQuery({ queryKey: translationKeys.cache(), queryFn: () => client.translationCacheStats() })
  const [clearing, setClearing] = useState(false)
  const [failed, setFailed] = useState(false)
  const clear = () => {
    setClearing(true)
    setFailed(false)
    client.clearTranslations().then(
      () => queryClient.invalidateQueries({ queryKey: translationKeys.cache() }),
      () => setFailed(true),
    ).finally(() => setClearing(false))
  }
  const count = stats.data?.count ?? 0
  const megabytes = (stats.data?.bytes ?? 0) / (1024 * 1024)
  const summary = count === 0 ? t('settings:translationCacheEmpty')
    : t('settings:translationCacheCount', { count, size: megabytes < 0.05 ? t('settings:translationCacheTiny') : `${megabytes.toFixed(1)} MB` })
  return <SettingsGroup title={t('settings:translationSaved')} anchor="translation.saved">
    <SettingsRow label={stats.isSuccess ? summary : t('settings:translationSaved')} description={t('settings:translationSavedDescription')}>
      {failed && <span role="alert" className="text-xs text-destructive">{t('settings:translationCacheClearFailed')}</span>}
      <Button variant="outline" size="sm" disabled={clearing || count === 0} onClick={clear}>{t('settings:translationCacheClear')}</Button>
    </SettingsRow>
  </SettingsGroup>
}
