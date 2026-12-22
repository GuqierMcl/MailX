import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, ErrorCode } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { assistantTarget, summaryTarget } from '@/features/ai/assistant-target'
import { useAssistantRun } from '@/features/ai/use-assistant-run'
import { useAiState } from '@/features/settings/ai-queries'
import { useSettings } from '@/features/settings/settings-queries'
import { occasionOn } from './calendar'

export type NowBriefingAvailability = {
  /** Whether the user can expand an on-demand briefing in the current profile scope. */
  available: boolean
  /** Connection display name for the consent dialog. */
  service: string
  /** Whether summary uses a separate connection from interactive chat. */
  separateConsent: boolean
}

export type NowBriefingRun = {
  /** Markdown text of the briefing (streaming or completed). */
  text: string
  /** A briefing run is currently streaming or starting. */
  working: boolean
  /** A refresh run is in progress while previous briefing text remains on screen. */
  refreshing: boolean
  /** Completion timestamp of the shown briefing, or null while streaming/empty. */
  completedAt: Date | null
  /** True when the run failed with no kept briefing to display. */
  failed: boolean
  /** Error code of the failed briefing run, when `failed` is true. */
  error: ErrorCode | null
  /** True when the user stopped the initial run before any completed briefing was kept. */
  canceled: boolean
  /** The summary connection requires user consent before sending overview facts. */
  needsConsent: boolean
  /** Re-generates the briefing, skipping the host's 30-minute cache. */
  refresh: () => void
  /** Cancels an active briefing run. */
  stop: () => void
}

/**
 * Checks whether the on-demand daily briefing can be expanded in the current
 * profile scope without registering any assistant event listener until opened.
 */
export function useNowBriefingAvailability({
  client,
  ready,
  accounts,
  accountIds,
}: {
  client: MailxClient
  ready: boolean
  accounts: readonly Account[]
  accountIds?: string[] | null
}): NowBriefingAvailability {
  const settings = useSettings(client)
  const assistant = settings.data?.settings.assistant
  const excludedAccounts = assistant?.excludedAccounts ?? []
  const effectiveIds = accountIds ?? accounts.map((account) => account.id)
  const scopeAllowed = effectiveIds.length === 0 || effectiveIds.some((id) => !excludedAccounts.includes(id))
  const on = assistant?.enabled === true && scopeAllowed
  const ai = useAiState(client, on)
  const chatTarget = on ? assistantTarget(ai.data, assistant) : null
  const target = on ? summaryTarget(ai.data, assistant) : null
  return {
    available: target !== null && ready,
    service: target?.connection.name ?? '',
    separateConsent: Boolean(target && chatTarget && target.connection.id !== chatTarget.connection.id),
  }
}

/**
 * Active briefing run hook, mounted lazily only while the briefing panel is
 * expanded. Starts a cached `nowBriefing` run on mount, cancels on unmount or
 * scope change, auto-retries if consent is granted elsewhere, and isolates
 * results by `scopeKey` so profile switches never bleed.
 */
export function useNowBriefingRun({
  client,
  since,
  dayStarts,
  accountIds,
  separateConsent,
}: {
  client: MailxClient
  since: string
  dayStarts: string[]
  accountIds?: string[] | null
  separateConsent: boolean
}): NowBriefingRun {
  const settings = useSettings(client)
  const assistant = settings.data?.settings.assistant
  const { start, cancel, state, text, finishedAt, error } = useAssistantRun(client)
  const { i18n } = useTranslation()
  const scopeKey = JSON.stringify(accountIds ?? null)
  const [runScope, setRunScope] = useState<string | null>(null)
  const latest = useRef({ since, dayStarts, accountIds, language: i18n.language, scopeKey })
  useEffect(() => { latest.current = { since, dayStarts, accountIds, language: i18n.language, scopeKey } })

  const begin = useCallback((fresh: boolean) => {
    const { since, dayStarts, accountIds, language, scopeKey: startedScope } = latest.current
    setRunScope(startedScope)
    const found = occasionOn(new Date(), language)
    const occasion = found ? (found.kind === 'holiday' ? found.holiday : found.term) : undefined
    void start({
      type: 'nowBriefing',
      since,
      dayStarts,
      ...(accountIds != null ? { accountIds } : {}),
      fresh,
      ...(occasion ? { occasion } : {}),
    }).then((snapshot) => {
      if (snapshot && latest.current.scopeKey !== startedScope) {
        void client.assistantCancel(snapshot.runId).catch(() => undefined)
      }
    })
  }, [client, start])

  const startedScope = useRef<string | null>(null)
  useEffect(() => {
    if (startedScope.current === scopeKey) return
    if (startedScope.current !== null) cancel()
    startedScope.current = scopeKey
    begin(false)
  }, [scopeKey, begin, cancel])

  const forCurrentScope = runScope === scopeKey
  const scopedState = forCurrentScope ? state : 'idle'

  // Consent granted elsewhere (SummaryLine, chat, another window) while awaiting consent: retry once.
  const consented = separateConsent ? (assistant?.summaryConsented ?? assistant?.consented ?? null) : (assistant?.consented ?? null)
  const waitingFor = useRef<typeof consented | undefined>(undefined)
  useEffect(() => {
    if (scopedState !== 'awaitingConsent') { waitingFor.current = undefined; return }
    if (waitingFor.current === undefined) { waitingFor.current = consented; return }
    if (consented && consented !== waitingFor.current) {
      waitingFor.current = consented
      begin(false)
    }
  }, [scopedState, consented, begin])

  const live = forCurrentScope && (scopedState === 'completed' || scopedState === 'running' || scopedState === 'awaitingConfirmation' || scopedState === 'canceled') ? text.trim() : ''
  const running = forCurrentScope && (scopedState === 'running' || scopedState === 'awaitingConfirmation')
  const finished = forCurrentScope && scopedState === 'completed' && live !== ''

  const [kept, setKept] = useState<{ scopeKey: string; text: string; at: Date | null } | null>(null)
  if (finished && (kept?.scopeKey !== scopeKey || kept.text !== live || kept.at !== finishedAt)) {
    setKept({ scopeKey, text: live, at: finishedAt })
  }
  const activeKept = kept?.scopeKey === scopeKey ? kept : null
  const holding = activeKept !== null
  const busy = forCurrentScope && (scopedState === 'starting' || running)
  const failed = forCurrentScope && !holding && scopedState === 'failed' && error !== 'assistantDisabled'
  const canceled = forCurrentScope && !holding && scopedState === 'canceled'

  const refresh = useCallback(() => begin(true), [begin])
  const stop = useCallback(() => {
    if (busy) cancel()
  }, [busy, cancel])

  return {
    text: finished ? live : holding ? activeKept.text : live,
    working: running || (holding && busy),
    refreshing: holding && busy,
    completedAt: finished ? finishedAt : holding ? activeKept.at : null,
    failed,
    error: failed ? error : null,
    canceled,
    needsConsent: forCurrentScope && scopedState === 'awaitingConsent',
    refresh,
    stop,
  }
}
