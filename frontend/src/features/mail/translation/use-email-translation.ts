import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { AiConsent, EmailDetail, TranslationComparisonLayout, TranslationComparisonStyle, TranslationSettings, TranslationStatus } from '@/generated/accounts'
import { translationTarget, useAiState } from '@/features/settings/ai-queries'
import { useSettings, useUpdateTranslation } from '@/features/settings/settings-queries'
import { clientFailureCode, MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { translationKeys } from '@/lib/query-client'
import { AI_PROVIDER, needsKey, TRANSLATION_PROVIDER_NAMES } from './languages'

/** How many messages the session remembers a choice for; the oldest are forgotten first. */
const MEMORY_LIMIT = 200

type Showing = 'original' | 'translation' | 'comparison'
export type TranslationPhase = 'idle' | 'translating' | 'translated' | 'error'

/** What the user chose for one message earlier in this app session. Never persisted. */
type Remembered = { mode?: Showing; dismissed?: boolean }

type State = {
  id: string
  status: TranslationStatus | null
  busy: boolean
  /** The failure that ended the last attempt; `translationCancelled` never lands here. */
  error: { failure: unknown } | null
  showing: Showing
  /** The translation has been on screen for this message (so "showing the original" is a choice, not the default). */
  viewed: boolean
  dismissed: boolean
  /** A language picked from the menu: the status call only knows the configured target. */
  override: { target: string; basis: string } | null
  /** Grows with every new translation so the translated document is prepared afresh. */
  generation: number
  /** Waiting for the user's consent before the first translation; `target` is what they asked for. */
  consent: { target: string | undefined } | null
}

const fresh = (id: string, memory: Map<string, Remembered>): State => {
  const remembered = memory.get(id)
  return {
    id, status: null, busy: false, error: null, showing: remembered?.mode ?? 'original', viewed: remembered?.mode !== undefined,
    dismissed: remembered?.dismissed ?? false, override: null, generation: 0, consent: null,
  }
}

/** Whether the user has agreed to send mail to what translation would use now; the core enforces the same rule. */
const hasConsent = (settings: TranslationSettings, binding: AiConsent | null) => {
  if (settings.consentedProvider !== settings.provider) return false
  if (settings.provider !== AI_PROVIDER) return true
  return binding !== null && settings.consentedAi?.connectionId === binding.connectionId && settings.consentedAi.baseUrl === binding.baseUrl
}

/** Settings that change what the status call answers, or whether a translation can run. */
const basisOf = (settings: TranslationSettings) => `${settings.targetLanguage}|${settings.includeQuotes}`

/**
 * Translation of the opened message: one place that the toolbar, the notice bar,
 * the body, the consent dialog and the command palette all read. Everything that
 * happens to a message other than the opened one is ignored, and leaving a
 * message that is still translating cancels it.
 */
export function useEmailTranslation(client: MailxClient, email: EmailDetail | null, openSettings: () => void) {
  const settingsQuery = useSettings(client)
  const settings = settingsQuery.data?.settings.translation ?? null
  const keys = useQuery({ queryKey: translationKeys.keys(), queryFn: () => client.translationKeys() })
  const update = useUpdateTranslation(client)

  const id = email?.summary.id ?? ''
  // Device-only sent copies and messages without an HTML document have nothing to translate.
  const eligible = Boolean(email && !email.summary.localOnly && email.summary.bodyState === 'ready' && email.body?.hasHtml)
  const provider = settings?.provider ?? null
  // A keyless service is ready as it is; a keyed one needs its saved key.
  const keyless = provider !== null && !needsKey(provider)
  // The AI service is ready once a model resolves; the connection it reaches is who gets the text, so consent is tied to it.
  const ai = useAiState(client, provider === AI_PROVIDER)
  const aiTarget = provider === AI_PROVIDER ? translationTarget(ai.data) : null
  const aiBinding: AiConsent | null = aiTarget ? { connectionId: aiTarget.connection.id, baseUrl: aiTarget.connection.baseUrl } : null
  const configured = provider === AI_PROVIDER ? aiBinding !== null
    : provider !== null && (keyless || Boolean(keys.data?.some((key) => key.provider === provider && key.configured)))

  const [memory] = useState(() => new Map<string, Remembered>())
  const [stored, setStored] = useState<State>(() => fresh(id, memory))
  const stateRef = useRef(stored)
  const idRef = useRef(id)
  const latest = useRef({ settings, configured, aiBinding })
  const runs = useRef(0)
  /** Moves whenever a translation starts, ends or is stopped, so a status answer asked for earlier can be told apart. */
  const epoch = useRef(0)
  /** Set while a retranslate has already cleared the cached DB row and is awaiting the replacement translation. */
  const clearedForRetranslate = useRef<string | null>(null)
  useLayoutEffect(() => {
    if (clearedForRetranslate.current && clearedForRetranslate.current !== id) {
      clearedForRetranslate.current = null
    }
    idRef.current = id
    latest.current = { settings, configured, aiBinding }
  })
  // A message other than the one the state belongs to starts from scratch.
  const state = stored.id === id ? stored : fresh(id, memory)

  const patch = useCallback((forId: string, change: Partial<State> | ((state: State) => Partial<State>)) => {
    if (idRef.current !== forId) return
    const base = stateRef.current.id === forId ? stateRef.current : fresh(forId, memory)
    const next = { ...base, ...(typeof change === 'function' ? change(base) : change) }
    stateRef.current = next
    setStored(next)
  }, [memory])

  const remember = useCallback((forId: string, change: Remembered) => {
    const next = { ...memory.get(forId), ...change }
    memory.delete(forId)
    memory.set(forId, next)
    if (memory.size > MEMORY_LIMIT) memory.delete(memory.keys().next().value as string)
  }, [memory])

  const begin = useCallback((forId: string, target: string | undefined) => {
    const run = ++runs.current
    epoch.current += 1
    const basis = latest.current.settings ? basisOf(latest.current.settings) : ''
    patch(forId, { busy: true, error: null, consent: null })
    client.translateEmail(forId, target).then((status) => {
      if (runs.current !== run) return
      epoch.current += 1
      if (clearedForRetranslate.current === forId) clearedForRetranslate.current = null
      const base = stateRef.current.id === forId ? stateRef.current : fresh(forId, memory)
      const nextShowing: Showing = base.showing === 'comparison' ? 'comparison' : 'translation'
      remember(forId, { mode: nextShowing })
      patch(forId, (current) => ({
        busy: false, status, showing: current.showing === 'comparison' ? 'comparison' : 'translation', viewed: true, generation: current.generation + 1,
        override: target ? { target: status.targetLanguage, basis } : null,
      }))
    }, (failure: unknown) => {
      if (runs.current !== run) return
      epoch.current += 1
      const wasCleared = clearedForRetranslate.current === forId
      if (wasCleared) {
        clearedForRetranslate.current = null
        remember(forId, { mode: 'original' })
      }
      const clearedPatch = (current: State): Partial<State> => (
        wasCleared
          ? { status: current.status ? { ...current.status, translation: null } : null, showing: 'original' }
          : {}
      )
      const code = clientFailureCode(failure)
      if (code === 'translationCancelled') patch(forId, (current) => ({ busy: false, ...clearedPatch(current) }))
      else if (code === 'translationConsentRequired') patch(forId, (current) => ({ busy: false, consent: { target }, ...clearedPatch(current) }))
      else patch(forId, (current) => ({ busy: false, error: { failure }, ...clearedPatch(current) }))
    })
  }, [client, memory, patch, remember])

  const translate = useCallback((target?: string) => {
    const forId = idRef.current
    if (!forId) return
    const { settings: current, configured: ready, aiBinding: binding } = latest.current
    if (!current?.provider || !ready) {
      patch(forId, { error: { failure: new MailxClientError({ code: 'translationNotConfigured', message: '', field: null }) } })
    } else if (!hasConsent(current, binding)) patch(forId, { consent: { target } })
    else begin(forId, target)
  }, [begin, patch])

  const cancel = useCallback(() => {
    const forId = idRef.current
    if (!forId) return
    runs.current += 1
    epoch.current += 1
    const wasCleared = clearedForRetranslate.current === forId
    if (wasCleared) {
      clearedForRetranslate.current = null
      remember(forId, { mode: undefined })
    }
    patch(forId, (current) => ({
      busy: false,
      ...(wasCleared ? { status: current.status ? { ...current.status, translation: null } : null, showing: 'original' as const } : {}),
    }))
    void client.cancelTranslation(forId).catch(() => undefined)
  }, [client, patch, remember])

  // Leaving a message that is still translating stops the work.
  useEffect(() => {
    const leaving = id
    return () => {
      const current = stateRef.current
      if (leaving && current.id === leaving && current.busy) {
        runs.current += 1
        void client.cancelTranslation(leaving).catch(() => undefined)
      }
    }
  }, [client, id])

  const signature = settings
    ? JSON.stringify([configured, settings.provider, settings.targetLanguage, settings.suggest, settings.neverSuggest,
      settings.alwaysTranslate, settings.includeQuotes, settings.consentedProvider, settings.consentedAi, aiBinding])
    : null
  useEffect(() => {
    if (!id || !eligible || signature === null) return
    let live = true
    const basis = latest.current.settings ? basisOf(latest.current.settings) : ''
    const startedAt = epoch.current
    client.translationStatus(id).then((incoming) => {
      // A translation that began or ended since this was asked has a newer answer than this one.
      if (!live || idRef.current !== id || epoch.current !== startedAt) return
      const remembered = memory.get(id)
      patch(id, (current) => {
        let status = incoming
        let override = current.override
        if (override && override.basis !== basis) override = null
        // The status call reports the configured target; a language picked from the menu stays until the setting changes.
        if (override && current.status && incoming.targetLanguage !== override.target) {
          status = { ...incoming, targetLanguage: current.status.targetLanguage, translation: current.status.translation }
        }
        let showing = current.showing
        if (!status.translation) showing = 'original'
        else if (!current.status) showing = remembered?.mode ?? (status.autoTranslate ? 'translation' : 'original')
        return { status, override, showing, viewed: current.viewed || showing !== 'original' }
      })
      const current = stateRef.current
      if (incoming.autoTranslate && !incoming.translation && remembered?.mode !== 'original' && !current.busy && !current.error && !current.override) {
        translate()
      }
    }, () => undefined)
    return () => { live = false }
  }, [client, id, eligible, signature, memory, patch, translate])

  const status = state.status
  const translation = status?.translation ?? null
  const showingTranslation = state.showing !== 'original' && translation !== null
  const phase: TranslationPhase = state.busy ? 'translating' : state.error ? 'error' : translation ? 'translated' : 'idle'

  const showOriginal = useCallback(() => {
    const forId = idRef.current
    if (!forId) return
    remember(forId, { mode: 'original' })
    patch(forId, { showing: 'original', viewed: true })
  }, [patch, remember])

  const showTranslation = useCallback(() => {
    const forId = idRef.current
    if (!forId) return
    remember(forId, { mode: 'translation' })
    patch(forId, { showing: 'translation', viewed: true })
  }, [patch, remember])

  const toggleComparison = useCallback(() => {
    const forId = idRef.current
    const current = stateRef.current
    if (!forId || current.id !== forId || !current.status?.translation || current.showing === 'original') return
    const showing = current.showing === 'comparison' ? 'translation' : 'comparison'
    remember(forId, { mode: showing })
    patch(forId, { showing })
  }, [patch, remember])

  const toggle = useCallback(() => {
    const current = stateRef.current
    if (current.busy) return
    if (current.id === idRef.current && current.status?.translation) {
      if (current.showing !== 'original') showOriginal()
      else showTranslation()
    } else translate()
  }, [showOriginal, showTranslation, translate])

  const dismiss = useCallback(() => {
    const forId = idRef.current
    if (!forId) return
    remember(forId, { dismissed: true })
    patch(forId, { dismissed: true })
  }, [patch, remember])

  const dismissError = useCallback(() => {
    const forId = idRef.current
    if (forId) patch(forId, { error: null })
  }, [patch])

  /** The translated document could not be prepared: say so, and go back to the original. */
  const failBody = useCallback((failure: unknown) => {
    const forId = idRef.current
    if (!forId) return
    remember(forId, { mode: 'original' })
    patch(forId, { showing: 'original', error: { failure } })
  }, [patch, remember])

  const retranslate = useCallback(() => {
    const forId = idRef.current
    if (!forId) return
    const target = stateRef.current.override?.target ?? stateRef.current.status?.targetLanguage
    void client.clearTranslation(forId).catch(() => undefined).then(() => {
      if (idRef.current !== forId) return
      const { settings: current, configured: ready, aiBinding: binding } = latest.current
      if (!current?.provider || !ready || !hasConsent(current, binding)) {
        patch(forId, (state) => ({ status: state.status ? { ...state.status, translation: null } : null, showing: 'original' }))
        translate(target)
        return
      }
      // Keep the currently visible translation on screen while the fresh
      // translation runs so retranslating never flashes back to the original.
      clearedForRetranslate.current = forId
      begin(forId, target)
    })
  }, [begin, client, patch, translate])

  const confirmConsent = useCallback(async () => {
    const forId = idRef.current
    const wanted = stateRef.current.consent
    const { settings: current, aiBinding: binding } = latest.current
    if (!forId || !wanted || !current?.provider || (current.provider === AI_PROVIDER && !binding)) return
    // The dialog closes at once; a second click cannot save twice.
    patch(forId, { consent: null })
    try {
      // The other services leave `consentedAi` as it was.
      await update.mutateAsync(current.provider === AI_PROVIDER ? { consentedProvider: current.provider, consentedAi: binding } : { consentedProvider: current.provider })
    } catch (failure) {
      patch(forId, { error: { failure } })
      return
    }
    begin(forId, wanted.target)
  }, [begin, patch, update])

  const cancelConsent = useCallback(() => {
    const forId = idRef.current
    if (forId) patch(forId, { consent: null })
  }, [patch])

  /** Adds the detected language to one list (and takes it off the other), or removes it again. */
  const toggleLanguageList = useCallback((list: 'always' | 'never') => {
    const code = stateRef.current.status?.detectedLanguage
    const current = latest.current.settings
    if (!code || !current) return
    const always = new Set(current.alwaysTranslate)
    const never = new Set(current.neverSuggest)
    const [mine, other] = list === 'always' ? [always, never] : [never, always]
    if (mine.has(code)) mine.delete(code)
    else { mine.add(code); other.delete(code) }
    update.mutate({ alwaysTranslate: [...always], neverSuggest: [...never] })
  }, [update])

  const setComparisonLayout = useCallback((comparisonLayout: TranslationComparisonLayout) => {
    update.mutate({ comparisonLayout })
  }, [update])

  const setComparisonStyle = useCallback((comparisonStyle: TranslationComparisonStyle) => {
    update.mutate({ comparisonStyle })
  }, [update])

  const detected = status?.detectedLanguage ?? null
  return {
    /** Whether this message can be translated at all; otherwise the feature is absent. */
    available: eligible,
    aiProvider: provider === AI_PROVIDER,
    loadingAiModel: provider === AI_PROVIDER && ai.isPending,
    /** A service is chosen and ready: a keyless one, or one with a saved key. */
    configured,
    keyless,
    serviceName: provider ? TRANSLATION_PROVIDER_NAMES[provider] : null,
    phase,
    showing: state.showing,
    status,
    error: state.error?.failure ?? null,
    hasError: state.error !== null,
    dismissed: state.dismissed,
    /** The translation has been on screen, so "showing the original" is the user's choice. */
    viewed: state.viewed,
    target: state.override?.target ?? status?.targetLanguage ?? null,
    generation: state.generation,
    subject: showingTranslation ? translation.subject : null,
    translationVisible: showingTranslation,
    comparing: showingTranslation && state.showing === 'comparison',
    comparisonLayout: settings?.comparisonLayout ?? 'inline',
    comparisonStyle: settings?.comparisonStyle ?? 'quote',
    detectedLanguage: detected,
    alwaysTranslating: detected !== null && Boolean(settings?.alwaysTranslate.includes(detected)),
    neverSuggesting: detected !== null && Boolean(settings?.neverSuggest.includes(detected)),
    // For the AI service the dialog names the connection that gets the text, not "AI".
    consentService: state.consent && provider ? (aiTarget ? aiTarget.connection.name : TRANSLATION_PROVIDER_NAMES[provider]) : null,
    translate, cancel, toggle, showOriginal, showTranslation, toggleComparison, setComparisonLayout, setComparisonStyle, dismiss, dismissError, failBody, retranslate,
    confirmConsent, cancelConsent, toggleLanguageList, openSettings,
  }
}

export type EmailTranslation = ReturnType<typeof useEmailTranslation>
