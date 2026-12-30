import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ArrowLeft01Icon, ChatAdd01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { AiMark } from '@/features/ai/ai-mark'
import { AiConsentDialog } from '@/features/ai/ai-consent-dialog'
import { ChatEnvContext, type ChatEnv } from '@/features/ai/chat-env'
import { ChatHistory } from '@/features/ai/chat-history'
import { ChatInput } from '@/features/ai/chat-input'
import type { ChatMentionSources } from '@/features/ai/chat-mention-utils'
import { ChatMessages } from '@/features/ai/chat-messages'
import type { AssistantChat } from '@/features/ai/use-assistant-chat'
import { toast } from '@/components/ui/toast'
import { useStickToBottom } from '@/features/ai/use-stick-to-bottom'
import { escapeBelongsToSomethingElse } from '@/features/mail/use-close-on-escape'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { Account, Folder } from '@/generated/accounts'
import type { Mailbox } from '@/features/mail/mailbox'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { requestSettings } from '@/features/settings/settings-requests'
import { cn } from '@/lib/utils'
import type { NowSuggestion } from './now-suggestions'
import { useViewSwap } from './use-view-swap'

type View = 'overview' | 'conversation'

const WAITING_CARD = '[data-slot="confirm-card"][data-status="waiting"]'
const SUGGESTION_CLOSE_MS = 220
const SUGGESTION_STAGGER_MS = 35

/** What was asked when consent was missing: repeated once the user agrees. */
type Waiting =
  | { kind: 'send'; message: string }
  | { kind: 'retry' }
  | { kind: 'regenerate' }
  | { kind: 'continue' }
  | { kind: 'edit'; messageId: string; message: string }

/** A small floating button above the input: it fades in with a slight rise. */
function Pill({ onClick, children, className }: { onClick: () => void; children: ReactNode; className?: string }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn('animate-chat-rise pointer-events-auto flex max-w-full items-center gap-1.5 rounded-full bg-background px-3 py-1.5 text-xs text-foreground shadow-sm ring-1 ring-foreground/10 outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring', className)}
    >
      {children}
    </button>
  )
}

/**
 * The assistant's part of the Now page (now-page.md 6, ai-chat-ui.md 5): the input at the bottom of the
 * page and the conversation view that replaces the overview after the first message. `children` is
 * the overview. The conversation itself lives in `chat`, above the page, so it survives leaving it;
 * which of the two views shows is this page's own state (it opens on the overview).
 *
 * The overview and the conversation trade places with a short fade and a slight shift of the live
 * views (`useViewSwap`); reduced motion swaps at once. The input is mounted once outside both, so its
 * text and focus ride through the change.
 */
export function NowChatShell({ client, chat, usable, globalMailScope, service, summary, suggestions = [], mentionSources, onConversationChange, onOpenEmail, onOpenDraft, onOpenContact, accounts, folders, onSelectMailbox, focusToken = 0, openConversation = false, queuedPrompt, onQueuedPromptHandled, children }: {
  client: MailxClient
  /** Null where no conversation is kept (no provider): the page is then just the overview. */
  chat: AssistantChat | null
  usable: boolean
  globalMailScope?: boolean
  /** The connection's name, for the consent dialog. */
  service: string
  /** The one-line summary the conversation view keeps at its top (greeting and counts). */
  summary: string
  /** Local prompt suggestions offered on hover/focus of the input while on the overview. */
  suggestions?: NowSuggestion[]
  /** Local mention candidates for `@` lookup in the chat input. */
  mentionSources?: ChatMentionSources
  /** Notifies the host page when the conversation view opens or closes, so the backdrop can recede. */
  onConversationChange?: (active: boolean) => void
  onOpenEmail: (email: { id: string; accountId: string }) => void
  onOpenDraft: (draftId: string) => void
  onOpenContact?: (contactId: string) => void
  /** What the folder cards in replies are drawn from, and how a click on one opens its mailbox. */
  accounts: Account[]
  folders: Folder[]
  onSelectMailbox: (mailbox: Mailbox) => void
  /** Changes when something outside asks to start typing (the command palette). */
  focusToken?: number
  /** Opens on the conversation (when there is one) instead of the overview. Read when the page mounts. */
  openConversation?: boolean
  /** One-shot prompt requested from an overview module (e.g. summarize an attachment or week). */
  queuedPrompt?: { text: string; id: number } | null
  onQueuedPromptHandled?: () => void
  children: ReactNode
}) {
  useTranslation()
  const reduced = usePrefersReducedMotion()
  const [view, setView] = useState<View>(() => (openConversation && (chat?.messages.length ?? 0) > 0 ? 'conversation' : 'overview'))
  const [input, setInput] = useState<HTMLTextAreaElement | null>(null)
  const footer = useRef<HTMLDivElement | null>(null)
  const shell = useRef<HTMLDivElement | null>(null)
  /** What stopped for consent, and the words to put back if the user declines. */
  const [waiting, setWaiting] = useState<Waiting | null>(null)
  const granted = useRef(false)
  const [restore, setRestore] = useState<{ text: string; key: number } | null>(null)
  const [cardShown, setCardShown] = useState(false)
  const [typing, setTyping] = useState(false)
  const [mentionOpen, setMentionOpen] = useState(false)
  const [suggestionsOpen, setSuggestionsOpen] = useState(false)
  const closeTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const inputArea = useRef<HTMLDivElement | null>(null)
  const clearCloseTimer = useCallback(() => {
    if (closeTimer.current) { clearTimeout(closeTimer.current); closeTimer.current = null }
  }, [])
  useEffect(() => clearCloseTimer, [clearCloseTimer])

  const messages = chat?.messages ?? []
  const hasMessages = messages.length > 0
  const chatOn = chat !== null && usable
  // With the assistant gone, a conversation that exists stays readable; there is just no input.
  const conversation = view === 'conversation' && chat !== null && (chatOn || hasMessages)
  const busy = chat?.busy ?? false
  useEffect(() => {
    onConversationChange?.(conversation)
  }, [conversation, onConversationChange])

  const phase = useViewSwap(conversation, reduced)
  // The conversation stays on screen while it leaves. The overview behind it is out of reach (inert, hidden from
  // assistive tech) from the start of the swap, and not drawn at all once the swap is over.
  const showConversation = conversation || phase === 'to-overview'
  const overviewHidden = conversation && phase === null
  const go = useCallback((next: View) => setView(next), [])

  const { attach, node: scroller, atBottom, scrollToBottom, onScroll, onWheel } = useStickToBottom(messages, { reduced, enabled: conversation })

  // Another conversation took the screen (picked from history): start at its end. Again a frame later, once the
  // long-ago messages that the browser skips have settled to their real height.
  const viewKey = chat?.viewKey ?? 0
  useLayoutEffect(() => {
    if (viewKey === 0) return
    scrollToBottom(false)
    const frame = requestAnimationFrame(() => scrollToBottom(false))
    return () => cancelAnimationFrame(frame)
  }, [scrollToBottom, viewKey])

  const send = useCallback((message: string) => {
    if (!chat) return
    void chat.send(message).then((result) => {
      if (result === 'consent') setWaiting({ kind: 'send', message })
      else if (result === 'sent' || result === 'failed') go('conversation')
    })
  }, [chat, go])

  const handledPromptId = useRef(0)
  useEffect(() => {
    if (!queuedPrompt || queuedPrompt.id === handledPromptId.current) return
    handledPromptId.current = queuedPrompt.id
    send(queuedPrompt.text)
    onQueuedPromptHandled?.()
  }, [queuedPrompt, send, onQueuedPromptHandled])

  const regenerate = useCallback(() => {
    if (!chat) return
    void chat.regenerate().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'regenerate' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])
  const retry = useCallback(() => {
    if (!chat) return
    void chat.retry().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'retry' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])
  const continueReply = useCallback(() => {
    if (!chat) return
    void chat.continueReply().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'continue' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])
  const leave = useCallback(() => go('overview'), [go])
  const newChat = useCallback(() => { chat?.reset(); go('overview') }, [chat, go])
  const openSettings = useCallback(() => requestSettings({ section: 'ai' }), [])
  const focusInput = useCallback(() => { input?.focus({ preventScroll: true }) }, [input])
  const editMessage = useCallback((messageId: string, message: string) => {
    if (!chat) return
    void chat.edit(messageId, message).then((result) => {
      if (result === 'consent') setWaiting({ kind: 'edit', messageId, message })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])
  const scrollToCard = useCallback(() => {
    // After the conversation is on screen the card exists; look next frame.
    requestAnimationFrame(() => document.querySelector(WAITING_CARD)?.scrollIntoView({ block: 'center', behavior: reduced ? 'auto' : 'smooth' }))
  }, [reduced])

  // Esc outside the field: stops a running reply, else goes back to the overview.
  const canEscape = Boolean(conversation && chat)
  const handleEscape = useEffectEvent((event: KeyboardEvent) => {
    if (!chat || event.key !== 'Escape' || escapeBelongsToSomethingElse(event)) return
    if (chat.busy) chat.stop()
    else leave()
  })
  useLayoutEffect(() => {
    if (!canEscape) return
    const onKeyDown = (event: KeyboardEvent) => handleEscape(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [canEscape])

  // The palette asks to type: a beat after it closes, so its own focus restoring does not win.
  const handled = useRef(0)
  useEffect(() => {
    if (!input || focusToken === handled.current) return
    const timer = setTimeout(() => { handled.current = focusToken; focusInput() }, 60)
    return () => clearTimeout(timer)
  }, [focusInput, focusToken, input])

  // The input's height decides how far the content must stay clear of it.
  useEffect(() => {
    const node = footer.current
    const root = shell.current
    if (!node || !root) return
    const measure = () => root.style.setProperty('--chat-footer-h', `${node.offsetHeight}px`)
    measure()
    if (typeof ResizeObserver === 'undefined') return () => root.style.removeProperty('--chat-footer-h')
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    return () => { observer.disconnect(); root.style.removeProperty('--chat-footer-h') }
  }, [chatOn])

  // Is the card waiting for an answer in view? If not, a pill leads to it.
  const pendingId = chat?.pending?.requestId ?? null
  useEffect(() => {
    const card = pendingId && conversation ? document.querySelector(WAITING_CARD) : null
    const root = scroller()
    // Without a way to look, or a card, count it as not in view: the pill is then the way to it.
    if (!card || !root || typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(([entry]) => setCardShown(entry.isIntersecting), { root, threshold: 0.5 })
    observer.observe(card)
    return () => { observer.disconnect(); setCardShown(false) }
  }, [conversation, pendingId, scroller])

  const env = useMemo<ChatEnv | null>(() => chat && {
    client, onOpenEmail, onOpenDraft, onOpenContact, accounts, folders, onOpenFolder: (folder) => onSelectMailbox({ kind: 'folder', folder }), respond: (approved, options) => { void chat.respond(approved, options) }, retry,
    newChat, openSettings,
    regenerate, continueReply, onEdit: editMessage,
    focusInput, undone: chat.undone, markUndone: chat.markUndone,
  }, [accounts, chat, client, continueReply, editMessage, focusInput, folders, newChat, onOpenContact, onOpenDraft, onOpenEmail, onSelectMailbox, openSettings, regenerate, retry])

  const showConfirmPill = chat?.pending && (!conversation || !cardShown)
  const canSuggest = !conversation && !hasMessages && !showConfirmPill && !typing && !mentionOpen && suggestions.length > 0
  const showSuggestions = canSuggest && suggestionsOpen

  const openSuggestions = () => {
    clearCloseTimer()
    if (canSuggest) setSuggestionsOpen(true)
  }
  const foldSuggestions = () => {
    clearCloseTimer()
    closeTimer.current = setTimeout(() => { closeTimer.current = null; setSuggestionsOpen(false) }, SUGGESTION_CLOSE_MS)
  }
  const onInputAreaKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!showSuggestions) return
    if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      clearCloseTimer()
      setSuggestionsOpen(false)
      focusInput()
      return
    }
    if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return
    const items = Array.from(inputArea.current?.querySelectorAll<HTMLButtonElement>('[data-slot="now-suggestion"]') ?? [])
    const index = items.indexOf(document.activeElement as HTMLButtonElement)
    if (index < 0) return
    event.preventDefault()
    items[Math.max(0, Math.min(items.length - 1, index + (event.key === 'ArrowUp' ? -1 : 1)))]?.focus()
  }

  return (
    <div ref={shell} data-slot="now-chat" className="absolute inset-0">
      {/* The overview stays mounted behind the conversation, so its scroll position and entrance are not replayed on return. */}
      <div
        data-slot="now-overview"
        data-phase={phase ?? undefined}
        inert={conversation}
        aria-hidden={conversation || undefined}
        className={cn('absolute inset-0', overviewHidden && 'invisible', phase && 'pointer-events-none will-change-[transform,opacity]', phase === 'to-conversation' && 'animate-view-out-up', phase === 'to-overview' && 'animate-view-in-down')}
      >
        {children}
        {/* Fixed at the island's top right, outside the scrolling column; it goes with the overview into the swap. */}
        {chatOn && chat && (
          <div data-slot="now-history" className="absolute top-2 right-3 z-10 sm:right-5">
            <ChatHistory
              client={client}
              chat={chat}
              onStartOver={newChat}
              onOpened={() => go('conversation')}
              className="text-muted-foreground/60 transition-colors duration-150 hover:text-foreground focus-visible:text-foreground data-popup-open:text-foreground motion-reduce:transition-none"
            />
          </div>
        )}
      </div>
      {showConversation && chat && env && (
        <div
          data-slot="now-conversation"
          data-phase={phase ?? undefined}
          inert={phase === 'to-overview'}
          aria-hidden={phase === 'to-overview' || undefined}
          className={cn('absolute inset-0 flex flex-col bg-background/82', phase && 'pointer-events-none will-change-[transform,opacity]', phase === 'to-conversation' && 'animate-view-in-up', phase === 'to-overview' && 'animate-view-out-down')}
        >
          <div className="mx-auto flex w-full max-w-190 shrink-0 items-center gap-1 px-2 pt-3 sm:px-8">
            <Button type="button" variant="ghost" size="lg" onClick={leave}>
              <HugeiconsIcon icon={ArrowLeft01Icon} aria-hidden strokeWidth={2} data-icon="inline-start" />
              {t('ai:chat.back')}
            </Button>
            <p className="min-w-0 flex-1 truncate px-2 text-sm text-muted-foreground">{summary}</p>
            <Button type="button" variant="ghost" size="lg" onClick={newChat}>
              <HugeiconsIcon icon={ChatAdd01Icon} aria-hidden strokeWidth={2} data-icon="inline-start" />
              {t('ai:chat.newConversation')}
            </Button>
            <ChatHistory client={client} chat={chat} onStartOver={newChat} />
          </div>
          <div ref={attach} onScroll={onScroll} onWheel={onWheel} data-slot="chat-scroller" className="relative min-h-0 flex-1 overflow-y-auto [overflow-anchor:none]">
            <div className="mx-auto w-full max-w-190 px-5 pt-4 sm:px-10" style={{ paddingBottom: 'calc(var(--chat-footer-h, 6rem) + 1.5rem)' }}>
              {/* A different conversation replaces the list under a new key: it fades in and none of its messages replay their entrance. */}
              <div key={viewKey} className={cn(viewKey > 0 && !reduced && 'animate-now-text-in')}>
                <ChatEnvContext value={env}>
                  <ChatMessages messages={messages} />
                </ChatEnvContext>
              </div>
            </div>
          </div>
        </div>
      )}

      {chatOn && chat && (
        <div
          ref={footer}
          data-slot="chat-footer"
          className={cn('pointer-events-none absolute inset-x-0 bottom-0 z-10 px-5 pt-8 pb-4 sm:px-10', !reduced && 'animate-chat-input-in')}
        >
          <div aria-hidden className="absolute inset-0 bg-linear-to-t from-background from-45% via-background/85 to-transparent" />
          <div className="relative mx-auto flex max-w-210 flex-col">
            <div className="mb-2 flex flex-wrap items-end justify-center gap-2 empty:hidden">
              {showConfirmPill && (
                <Pill onClick={() => { if (conversation) scrollToCard(); else { go('conversation'); scrollToCard() } }}>
                  <span className="size-1.5 rounded-full bg-amber-500" aria-hidden />
                  {t('ai:chat.confirmWaiting')}
                </Pill>
              )}
              {!conversation && hasMessages && (
                <Pill onClick={() => go('conversation')}>
                  <AiMark />
                  {busy ? t('ai:chat.resumeWorking') : t('ai:chat.resume')}
                </Pill>
              )}
              {conversation && !atBottom && (
                <Pill onClick={() => scrollToBottom()}>
                  <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden strokeWidth={2} className="size-3.5" />
                  {t('ai:chat.backToBottom')}
                </Pill>
              )}
            </div>
            <div
              ref={inputArea}
              onPointerEnter={openSuggestions}
              onPointerLeave={foldSuggestions}
              onFocus={openSuggestions}
              onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) foldSuggestions() }}
              onKeyDown={onInputAreaKeyDown}
              className="pointer-events-auto relative flex flex-col"
            >
              {showSuggestions && (
                <div className="pointer-events-none absolute right-0 bottom-full left-0 flex flex-col items-start">
                  <div
                    role="group"
                    aria-label={t('ai:suggest.label')}
                    data-slot="now-chat-suggestions"
                    className="pointer-events-auto flex max-w-full flex-col items-start gap-1.5 pb-2"
                  >
                    {suggestions.map((item, index) => (
                      <button
                        key={item.key}
                        type="button"
                        data-slot="now-suggestion"
                        onClick={() => { clearCloseTimer(); setSuggestionsOpen(false); send(item.text) }}
                        style={{ animationDelay: `${(suggestions.length - 1 - index) * SUGGESTION_STAGGER_MS}ms` }}
                        className={cn(
                          'max-w-full truncate rounded-full bg-background/95 px-3 py-1.5 text-left text-xs text-foreground shadow-sm ring-1 ring-(--ai-2)/30 outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring dark:bg-card/95',
                          'animate-in fade-in-0 fill-mode-both duration-200 ease-(--ease-out-soft)',
                          !reduced && 'slide-in-from-bottom-2',
                        )}
                      >
                        {item.text}
                      </button>
                    ))}
                  </div>
                </div>
              )}
              <div
                onInput={(event) => {
                  const target = event.target
                  if (target instanceof HTMLTextAreaElement) {
                    const nextTyping = target.value.trim().length > 0
                    setTyping(nextTyping)
                    if (nextTyping) setSuggestionsOpen(false)
                  }
                }}
              >
                <ChatInput
                  working={busy}
                  onSend={(message) => { setTyping(false); setSuggestionsOpen(false); send(message) }}
                  onStop={chat.stop}
                  onEscape={leave}
                  inputRef={setInput}
                  restore={restore}
                  mentionSources={mentionSources}
                  onReportFailure={reportFailureTo(client)}
                  onMentionOpenChange={setMentionOpen}
                />
              </div>
            </div>
            {globalMailScope && chat.toolsAvailable && <p className="px-4 pt-2 text-xs text-muted-foreground">{t('now:assistantAllAccounts')}</p>}
            {!chat.toolsAvailable && <p className="pointer-events-auto px-4 pt-2 text-xs text-muted-foreground">{t('ai:chat.noTools')}</p>}
          </div>
        </div>
      )}
      <AiConsentDialog
        client={client}
        service={service}
        open={waiting !== null}
        onOpenChange={(open) => {
          if (open) return
          const asked = waiting
          setWaiting(null)
          // Declined: the words go back into the field. Agreeing sets `granted` right after closing, in the same turn.
          queueMicrotask(() => {
            const agreed = granted.current
            granted.current = false
            if (asked?.kind === 'send' && !agreed) setRestore({ text: asked.message, key: Date.now() })
          })
        }}
        onGranted={() => {
          granted.current = true
          const asked = waiting
          if (!asked || !chat) return
          if (asked.kind === 'send') send(asked.message)
          else if (asked.kind === 'retry') retry()
          else if (asked.kind === 'regenerate') regenerate()
          else if (asked.kind === 'continue') continueReply()
          else editMessage(asked.messageId, asked.message)
        }}
      />
    </div>
  )
}
