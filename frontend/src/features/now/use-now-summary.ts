import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { MailxClient } from '@/lib/mailx-client'
import { assistantTarget, summaryTarget } from '@/features/ai/assistant-target'
import { useAssistantRun } from '@/features/ai/use-assistant-run'
import { useAiState } from '@/features/settings/ai-queries'
import { useSettings } from '@/features/settings/settings-queries'
import { occasionOn } from './calendar'

export type NowSummary = {
  /**
   * The AI sentence to show in place of the preset line; empty while there is none (or the first run
   * failed). Once a sentence has finished it stays until a refresh finishes with a new one: a running
   * or failed refresh never blanks it.
   */
  text: string
  /** A run is going: show the working treatment. */
  working: boolean
  /** A refresh is going while the previous sentence is still shown. */
  refreshing: boolean
  /** The shown sentence is finished; the host's completion time (a cached answer keeps its original one). */
  completedAt: Date | null
  /**
   * The first run failed and no sentence is kept, so only the preset line shows: offer a retry. Not
   * set while a run is going, when a sentence is kept (a failed refresh leaves it as it was), when
   * consent is missing, or when the assistant is off or has no model (retrying cannot help there).
   */
  failed: boolean
  /** The assistant is ready but has no consent yet: offer "用 AI 总结". */
  needsConsent: boolean
  /** The connection the mail would go to, for the consent dialog. */
  service: string
  /** When the summary uses a different connection than chat, grant consent for summary specifically. */
  separateConsent?: boolean
  /** Asks for a new sentence, skipping the host's cached one. */
  refresh: () => void
}

/**
 * The AI sentence on the Now page (now-page.md 5.1). When the assistant is on and a model is usable,
 * one `nowSummary` run starts once the overview is in, with the same `since` and `dayStarts` the page
 * uses. A missing consent leaves the preset line and an offer; a failure leaves the preset line, with a quiet
 * retry button when no earlier sentence is kept. Leaving the page cancels the run (the run hook does). Only a
 * refresh (or that retry) starts another, and it asks the host to skip its cache. The finished sentence is kept here, because the run hook
 * clears its text whenever it starts a run.
 */
export function useNowSummary({ client, enabled = true, ready, since, dayStarts, accountIds }: { client: MailxClient; enabled?: boolean; ready: boolean; since: string; dayStarts: string[]; accountIds?: string[] | null }): NowSummary {
  const settings = useSettings(client)
  const assistant = settings.data?.settings.assistant
  const excludedAccounts = assistant?.excludedAccounts ?? []
  const scopeAllowed = accountIds == null || accountIds.some((id) => !excludedAccounts.includes(id))
  const on = enabled && assistant?.enabled === true && scopeAllowed
  const ai = useAiState(client, on)
  const chatTarget = on ? assistantTarget(ai.data, assistant) : null
  const target = on ? summaryTarget(ai.data, assistant) : null
  const separateConsent = Boolean(target && chatTarget && target.connection.id !== chatTarget.connection.id)
  const usable = target !== null
  const { start, cancel, state, text, finishedAt, error } = useAssistantRun(client)
  const { i18n } = useTranslation()
  const scopeKey = JSON.stringify(accountIds ?? null)
  const [runScope, setRunScope] = useState<string | null>(null)
  // What the page is showing now; a refresh asks about the same period and profile scope, not a later one.
  const latest = useRef({ since, dayStarts, accountIds, language: i18n.language, on, scopeKey })
  useEffect(() => { latest.current = { since, dayStarts, accountIds, language: i18n.language, on, scopeKey } })
  const begin = useCallback((fresh: boolean) => {
    const { since, dayStarts, accountIds, language, scopeKey: startedScope } = latest.current
    setRunScope(startedScope)
    // What today is, by the same rules as the preset line. A closed id the host turns into a fact, never text.
    const found = occasionOn(new Date(), language)
    const occasion = found ? (found.kind === 'holiday' ? found.holiday : found.term) : undefined
    void start({
      type: 'nowSummary',
      since,
      dayStarts,
      ...(accountIds != null ? { accountIds } : {}),
      fresh,
      ...(occasion ? { occasion } : {}),
    }).then((snapshot) => {
      // A run can receive its ID after a profile switch or disable has already tried to cancel it.
      // Only cancel that stale snapshot ID so we never abort a newer profile's run.
      if (snapshot && (!latest.current.on || latest.current.scopeKey !== startedScope)) {
        void client.assistantCancel(snapshot.runId).catch(() => undefined)
      }
    })
  }, [client, start])
  const refresh = useCallback(() => begin(true), [begin])
  const startedScope = useRef<string | null>(null)
  useEffect(() => {
    if ((!on || startedScope.current !== scopeKey) && startedScope.current !== null) {
      startedScope.current = null
      cancel()
    }
  }, [on, scopeKey, cancel])
  useEffect(() => {
    if (!usable || !ready || startedScope.current === scopeKey) return
    startedScope.current = scopeKey
    begin(false)
  }, [usable, ready, scopeKey, begin])
  // Consent given elsewhere (the chat, another window) while this line waits for it: try again once.
  const consented = separateConsent ? (assistant?.summaryConsented ?? assistant?.consented ?? null) : (assistant?.consented ?? null)
  const waitingFor = useRef<typeof consented | undefined>(undefined)
  const forCurrentScope = runScope === scopeKey
  const scopedState = forCurrentScope ? state : 'idle'
  useEffect(() => {
    if (!on || scopedState !== 'awaitingConsent') { waitingFor.current = undefined; return }
    if (waitingFor.current === undefined) { waitingFor.current = consented; return }
    if (consented && consented !== waitingFor.current) {
      waitingFor.current = consented
      begin(false)
    }
  }, [on, scopedState, consented, begin])

  const live = usable && forCurrentScope && (scopedState === 'completed' || scopedState === 'running' || scopedState === 'awaitingConfirmation') ? text.trim() : ''
  const running = usable && forCurrentScope && (scopedState === 'running' || scopedState === 'awaitingConfirmation')
  const finished = usable && forCurrentScope && scopedState === 'completed' && live !== ''
  // The last finished sentence and its time, keyed to the active profile scope so switching profiles never flashes the previous one.
  const [kept, setKept] = useState<{ scopeKey: string; text: string; at: Date | null } | null>(null)
  if (finished && (kept?.scopeKey !== scopeKey || kept.text !== live || kept.at !== finishedAt)) {
    setKept({ scopeKey, text: live, at: finishedAt })
  }
  const activeKept = kept?.scopeKey === scopeKey ? kept : null
  const holding = usable && activeKept !== null
  // A refused start (assistant off, no model) is not worth a retry.
  const failed = usable && forCurrentScope && !holding && scopedState === 'failed' && error !== 'assistantDisabled' && error !== 'aiNotConfigured'
  const busy = usable && forCurrentScope && (scopedState === 'starting' || running)
  return {
    // A refresh changes the line only when it completes (see SummaryLine); until then the kept sentence stays.
    text: finished ? live : holding ? activeKept.text : live,
    working: running || (holding && busy),
    refreshing: holding && busy,
    completedAt: finished ? finishedAt : holding ? activeKept.at : null,
    failed,
    needsConsent: usable && forCurrentScope && scopedState === 'awaitingConsent',
    service: target?.connection.name ?? '',
    separateConsent,
    refresh,
  }
}
