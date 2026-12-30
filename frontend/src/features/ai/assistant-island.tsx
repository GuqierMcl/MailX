import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react'
import { useQuery, useQueryClient, type InfiniteData } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Cancel01Icon, ChatAdd01Icon, CheckListIcon, Mail01Icon, MailEdit01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { IconButton } from '@/components/icon-button'
import { useContactDirectory } from '@/features/contacts/contact-directory'
import { useMailTags } from '@/features/mail/use-mail-tags'
import { useSettings } from '@/features/settings/settings-queries'
import { requestSettings } from '@/features/settings/settings-requests'
import { Island } from '@/features/shell/island'
import { ASSISTANT_DEFAULT, ASSISTANT_MAX, ASSISTANT_MIN, clampAssistantWidth } from '@/features/shell/layout-defaults'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { Account, ChatContext, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import type { Mailbox } from '@/features/mail/mailbox'
import type { MailxClient } from '@/lib/mailx-client'
import { composeKeys, mailKeys, ruleKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { AiConsentDialog } from './ai-consent-dialog'
import { AiMark } from './ai-mark'
import { capsuleSuggestions, type SuggestionFacts } from './capsule-suggestions'
import { ChatEnvContext, type ChatEnv } from './chat-env'
import { ChatHistory } from './chat-history'
import { ChatInput } from './chat-input'
import type { ChatMentionSources } from './chat-mention-utils'
import { ChatMessages } from './chat-messages'
import { useSharedAssistantChat } from './assistant-chat-context'
import { toast } from '@/components/ui/toast'
import { useStickToBottom } from './use-stick-to-bottom'
import { useDocumentVisible } from './use-document-visible'

/** What the user is looking at, as the island offers it to the next message. */
export type AssistantView = {
  context: ChatContext
  /** A short name for it: a subject, or "3 selected emails". */
  label: string
}

/** Same view, same key: a dismissed view stays dismissed until the screen shows something else. */
const viewKey = (view: AssistantView | null) => (view ? JSON.stringify(view.context) : '')

const VIEW_ICON = { email: Mail01Icon, emails: CheckListIcon, draft: MailEdit01Icon } as const

function placeholder(view: AssistantView | null) {
  switch (view?.context.type) {
    case 'email': return t('ai:island.placeholderEmail')
    case 'emails': return t('ai:island.placeholderEmails')
    case 'draft': return t('ai:island.placeholderDraft')
    default: return t('ai:chat.placeholder')
  }
}

/** Candidate placeholders rotated inside the resting capsule for the current view. */
function capsulePlaceholders(view: AssistantView | null): string[] {
  const base = placeholder(view)
  switch (view?.context.type) {
    case 'email':
      return [base, t('ai:island.capsuleHints.email.keyPoints'), t('ai:island.capsuleHints.email.todo'), t('ai:island.capsuleHints.email.reply')]
    case 'emails':
      return [base, t('ai:island.capsuleHints.emails.summarize'), t('ai:island.capsuleHints.emails.needReply'), t('ai:island.capsuleHints.emails.todos')]
    case 'draft':
      return [base, t('ai:island.capsuleHints.draft.review'), t('ai:island.capsuleHints.draft.typos'), t('ai:island.capsuleHints.draft.subject')]
    default:
      return [base, t('ai:island.capsuleHints.mail.important'), t('ai:island.capsuleHints.mail.needReply'), t('ai:island.capsuleHints.mail.deadlines')]
  }
}

const WAITING_CARD = '[data-slot="confirm-card"][data-status="waiting"]'

/** What was asked when consent was missing: repeated once the user agrees. */
type Waiting =
  | { kind: 'send'; message: string; context: ChatContext | null }
  | { kind: 'retry' }
  | { kind: 'regenerate' }
  | { kind: 'continue' }
  | { kind: 'edit'; messageId: string; message: string; context: ChatContext | null }

function Pill({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="animate-chat-rise pointer-events-auto flex max-w-full items-center gap-1.5 rounded-full bg-background px-3 py-1.5 text-xs text-foreground shadow-sm ring-1 ring-foreground/10 outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"
    >
      {children}
    </button>
  )
}

/** The grace before the opened capsule folds again, so a pointer moving onto a suggestion keeps it. */
const CLOSE_DELAY_MS = 300
/** Time between one suggestion's entrance and the next. */
const STAGGER_MS = 40
/** How long each rotating placeholder hint stays visible in the resting capsule. */
export const CAPSULE_ROTATE_MS = 5500

/**
 * The global AI capsule (ai-chat-ui.md 5.1): a small field-like button at the bottom right of the mail
 * island. A click opens the assistant's own island; the label says what it would be asked about.
 * Resting the pointer on it (or focusing it) widens it and rises a few suggestions above it, picked
 * afresh each time from local templates (`capsule-suggestions.ts`); choosing one asks it at once.
 */
export function AssistantCapsule({ view, onOpen, facts, onAsk }: {
  view: AssistantView | null
  onOpen: () => void
  /** What the suggestions may name, from data already on screen. */
  facts?: SuggestionFacts
  /** Opens the island and asks this, about the current view. */
  onAsk?: (message: string) => void
}) {
  useTranslation()
  const reduced = usePrefersReducedMotion()
  const visible = useDocumentVisible()
  const [open, setOpen] = useState(false)
  const [picks, setPicks] = useState<{ key: string; text: string }[]>([])
  const [hintState, setHintState] = useState({ index: 0, animated: false })
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const clear = () => { if (timer.current) { clearTimeout(timer.current); timer.current = null } }
  useEffect(() => clear, [])

  const context = view?.context ?? null
  const show = () => {
    if (!onAsk || open) return
    // A new pick on every opening, so the same three do not come back each time.
    setPicks(capsuleSuggestions(context, facts))
    setOpen(true)
  }
  const fold = () => {
    clear()
    timer.current = setTimeout(() => { timer.current = null; setOpen(false) }, CLOSE_DELAY_MS)
  }
  // What is on screen changed: the suggestions were for something else.
  const key = viewKey(view)
  const [shownFor, setShownFor] = useState(key)
  if (shownFor !== key) {
    setShownFor(key)
    setOpen(false)
    setHintState({ index: 0, animated: false })
  }

  const hints = capsulePlaceholders(view)
  const baseLabel = hints[0]
  const activeIndex = reduced ? 0 : hintState.index % hints.length
  const activeLabel = hints[activeIndex] ?? baseLabel

  useEffect(() => {
    if (reduced || !visible || open || hints.length <= 1) return
    const id = setInterval(() => {
      setHintState((current) => ({ index: (current.index + 1) % hints.length, animated: true }))
    }, CAPSULE_ROTATE_MS)
    return () => clearInterval(id)
  }, [reduced, visible, open, key, hints.length])

  const buttons = () => Array.from(root.current?.querySelectorAll<HTMLButtonElement>('button') ?? [])
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape' && open) {
      event.preventDefault()
      event.stopPropagation()
      setOpen(false)
      buttons().at(-1)?.focus()
      return
    }
    if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return
    const list = buttons()
    const index = list.indexOf(document.activeElement as HTMLButtonElement)
    if (index < 0) return
    event.preventDefault()
    list[Math.max(0, Math.min(list.length - 1, index + (event.key === 'ArrowUp' ? -1 : 1)))]?.focus()
  }

  return (
    <div
      ref={root}
      data-slot="assistant-capsule-area"
      onPointerEnter={() => { clear(); show() }}
      onPointerLeave={fold}
      onFocus={() => { clear(); show() }}
      onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) fold() }}
      onKeyDown={onKeyDown}
      className="absolute right-4 bottom-4 z-20 flex max-w-[calc(100%-2rem)] flex-col items-end gap-1.5"
    >
      {open && picks.length > 0 && (
        <div role="group" aria-label={t('ai:suggest.label')} className="flex max-w-full flex-col items-end gap-1.5">
          {picks.map((pick, index) => (
            <button
              key={pick.key}
              type="button"
              data-slot="assistant-suggestion"
              onClick={() => { setOpen(false); onAsk?.(pick.text) }}
              // Bottom first, as they rise from the capsule.
              style={{ animationDelay: `${(picks.length - 1 - index) * STAGGER_MS}ms` }}
              className={cn(
                'max-w-full truncate rounded-full bg-background/95 px-3 py-1.5 text-left text-xs text-foreground shadow-sm ring-1 ring-(--ai-2)/30 outline-none backdrop-blur-sm hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring dark:bg-card/95',
                'animate-in fade-in-0 fill-mode-both duration-200 ease-(--ease-out-soft)',
                !reduced && 'slide-in-from-bottom-2',
              )}
            >
              {pick.text}
            </button>
          ))}
        </div>
      )}
      <button
        type="button"
        data-slot="assistant-capsule"
        aria-label={baseLabel}
        onClick={onOpen}
        aria-keyshortcuts="Meta+J Control+J"
        aria-expanded={onAsk ? open : undefined}
        className={cn(
          'animate-chat-rise group/capsule flex h-9 max-w-full items-center gap-2 rounded-full bg-background/95 px-3.5 text-left text-sm text-muted-foreground shadow-md ring-1 ring-foreground/10 outline-none backdrop-blur-sm transition-[width,box-shadow,color] duration-(--motion-medium) ease-(--ease-out-soft) hover:text-foreground hover:shadow-lg focus-visible:ring-2 focus-visible:ring-ring dark:bg-card/95',
          open ? 'w-80' : 'w-56',
        )}
      >
        <AiMark className="size-4 shrink-0" />
        <span
          key={`${key}:${activeIndex}`}
          data-slot="assistant-capsule-label"
          className={cn(
            'min-w-0 flex-1 truncate',
            !reduced && hintState.animated && 'animate-in fade-in-0 slide-in-from-bottom-1 duration-300 ease-(--ease-out-soft)',
          )}
        >
          {activeLabel}
        </span>
      </button>
    </div>
  )
}

/** The left edge of the island: drag (or arrow keys) to change its width; a double click resets it. */
function WidthHandle({ width, onResize, onCommit }: {
  width: number
  onResize: (width: number) => void
  onCommit: (width: number) => void
}) {
  useTranslation()
  const drag = useRef<{ x: number; width: number; last: number } | null>(null)
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    event.preventDefault()
    event.currentTarget.setPointerCapture(event.pointerId)
    drag.current = { x: event.clientX, width, last: width }
  }
  const move = (event: PointerEvent<HTMLDivElement>) => {
    const start = drag.current
    if (!start) return
    // The island grows to the left: moving the pointer left widens it.
    start.last = clampAssistantWidth(start.width + start.x - event.clientX)
    onResize(start.last)
  }
  const up = () => {
    const start = drag.current
    drag.current = null
    if (start && start.last !== start.width) onCommit(start.last)
  }
  const key = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.shiftKey ? 64 : 16
    const next = event.key === 'ArrowLeft' ? width + step : event.key === 'ArrowRight' ? width - step
      : event.key === 'Home' ? ASSISTANT_MAX : event.key === 'End' ? ASSISTANT_MIN : null
    if (next === null) return
    event.preventDefault()
    const clamped = clampAssistantWidth(next)
    onResize(clamped)
    onCommit(clamped)
  }
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={t('ai:island.resize')}
      aria-valuemin={ASSISTANT_MIN}
      aria-valuemax={ASSISTANT_MAX}
      aria-valuenow={width}
      tabIndex={0}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={() => { onResize(ASSISTANT_DEFAULT); onCommit(ASSISTANT_DEFAULT) }}
      onKeyDown={key}
      className="group/handle absolute inset-y-4 -left-2 z-30 flex w-2 cursor-col-resize touch-none justify-center outline-none"
    >
      <span aria-hidden className="h-full w-0.5 rounded-full bg-transparent transition-colors duration-(--motion-fast) group-hover/handle:bg-foreground/15 group-focus-visible/handle:bg-ring group-active/handle:bg-foreground/25" />
    </div>
  )
}

/**
 * The assistant's own island beside the mail (ai-chat-ui.md 5.1). It shows the shared conversation (the
 * same one as the Now page) and offers what is on screen as the context of the next message: a chip
 * above the input that can be dismissed for as long as the view stays the same. Esc inside stops a reply
 * and never closes the mail beside it; the island closes with its button or Cmd/Ctrl+J.
 *
 * `overlay` floats it over the mail island when the window is too narrow for both side by side.
 */
export function AssistantIsland(props: Omit<IslandProps, 'chat'>) {
  const chat = useSharedAssistantChat()
  return chat ? <AssistantIslandView {...props} chat={chat} /> : null
}

type IslandProps = {
  client: MailxClient
  chat: NonNullable<ReturnType<typeof useSharedAssistantChat>>
  service: string
  view: AssistantView | null
  /** The saved width; dragging shows the new one at once and saves it when the drag ends. */
  width: number
  overlay: boolean
  onWidthCommit: (width: number) => void
  onClose: () => void
  onOpenEmail: (email: { id: string; accountId: string }) => void
  onOpenDraft: (draftId: string) => void
  onOpenContact?: (contactId: string) => void
  allAccountScope?: boolean
  accounts: Account[]
  folders: Folder[]
  onSelectMailbox: (mailbox: Mailbox) => void
  /** Changes when something outside asks to start typing. */
  focusToken: number
  /** A request to send now (a capsule suggestion or menu action); `key` changes for each one. */
  ask?: { message: string; context?: ChatContext | null; key: number } | null
  /** Called once an `ask` request has been consumed so closing and reopening never replays it. */
  onAskConsumed?: (key: number) => void
  /** Prefills the composer input (e.g. a quoted excerpt from the mail body) without auto-sending. */
  prefill?: { text: string; key: number } | null
  /** Called once a `prefill` request has been loaded into the composer input so closing and reopening never re-injects it. */
  onPrefillConsumed?: (key: number) => void
}

function AssistantIslandView({ client, chat, service, view, width, overlay, onWidthCommit, onClose, onOpenEmail, onOpenDraft, onOpenContact, allAccountScope, accounts, folders, onSelectMailbox, focusToken, ask, onAskConsumed, prefill, onPrefillConsumed }: IslandProps) {
  useTranslation()
  const reduced = usePrefersReducedMotion()
  const queryClient = useQueryClient()
  const contactDirectory = useContactDirectory()
  const { tags } = useMailTags(client)
  const rulesQuery = useQuery({
    queryKey: ruleKeys.list(),
    queryFn: () => client.listMailRules(),
    staleTime: 10_000,
  })
  const draftsQuery = useQuery({
    queryKey: composeKeys.drafts(),
    queryFn: () => client.listDrafts(),
    staleTime: 10_000,
  })
  const settings = useSettings(client)
  const excludedAiAccounts = useMemo(
    () => new Set(settings.data?.settings.assistant.excludedAccounts ?? []),
    [settings.data?.settings.assistant.excludedAccounts],
  )
  const accountsById = useMemo(() => new Map(accounts.map((account) => [account.id, account])), [accounts])
  const [emailCacheRev, setEmailCacheRev] = useState(0)
  useEffect(() => {
    const emailListsPrefix = mailKeys.emailLists()
    return queryClient.getQueryCache().subscribe((event) => {
      if (event.type !== 'updated' && event.type !== 'added' && event.type !== 'removed') return
      const key = event.query.queryKey
      if (key.length >= emailListsPrefix.length && emailListsPrefix.every((part, i) => key[i] === part)) {
        setEmailCacheRev((rev) => rev + 1)
      }
    })
  }, [queryClient])
  const cachedEmails = useMemo<EmailSummary[]>(() => {
    void emailCacheRev
    const queries = queryClient.getQueriesData<InfiniteData<EmailPage>>({ queryKey: mailKeys.emailLists() })
    const items: EmailSummary[] = []
    const seen = new Set<string>()
    for (const [, data] of queries) {
      if (!data?.pages) continue
      for (const page of data.pages) {
        for (const item of page.items) {
          if (excludedAiAccounts.has(item.accountId) || seen.has(item.id)) continue
          seen.add(item.id)
          items.push(item)
          if (items.length >= 60) return items
        }
      }
    }
    return items
  }, [queryClient, emailCacheRev, excludedAiAccounts])
  const mentionSources = useMemo<ChatMentionSources>(() => ({
    contacts: contactDirectory.contacts,
    emails: cachedEmails,
    folders,
    drafts: draftsQuery.data ?? [],
    tags,
    rules: rulesQuery.data ?? [],
    accountsById,
    excludedAccountIds: excludedAiAccounts,
  }), [contactDirectory.contacts, cachedEmails, folders, draftsQuery.data, tags, rulesQuery.data, accountsById, excludedAiAccounts])
  const [input, setInput] = useState<HTMLTextAreaElement | null>(null)
  /** The run that stopped for consent; `restore` puts a typed message back if the user declines. */
  const [waiting, setWaiting] = useState<Waiting | null>(null)
  const granted = useRef(false)
  const [restore, setRestore] = useState<{ text: string; key: number } | null>(null)
  const [dismissed, setDismissed] = useState<string | null>(null)
  const [cardShown, setCardShown] = useState(false)
  const [dragWidth, setDragWidth] = useState<{ from: number; value: number } | null>(null)
  const shown = dragWidth && dragWidth.from === width ? dragWidth.value : width

  const key = viewKey(view)
  const activeView = view && key !== dismissed ? view : null
  const messages = chat.messages
  const { attach, node: scroller, atBottom, scrollToBottom, onScroll, onWheel } = useStickToBottom(messages, { reduced })

  const focusInput = useCallback(() => { input?.focus({ preventScroll: true }) }, [input])
  // Opening the island (and every later request to type) puts the caret in the field.
  const handled = useRef(-1)
  useEffect(() => {
    if (!input || focusToken === handled.current) return
    handled.current = focusToken
    const frame = requestAnimationFrame(focusInput)
    return () => cancelAnimationFrame(frame)
  }, [focusInput, focusToken, input])

  const viewKeyOfChat = chat.viewKey
  useLayoutEffect(() => {
    if (viewKeyOfChat === 0) return
    scrollToBottom(false)
    const frame = requestAnimationFrame(() => scrollToBottom(false))
    return () => cancelAnimationFrame(frame)
  }, [scrollToBottom, viewKeyOfChat])

  const send = useCallback((message: string, context: ChatContext | null) => {
    void chat.send(message, context).then((result) => {
      if (result === 'consent') setWaiting({ kind: 'send', message, context })
    })
  }, [chat])

  const regenerate = useCallback(() => {
    void chat.regenerate().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'regenerate' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])

  const retry = useCallback(() => {
    void chat.retry().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'retry' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])

  const continueReply = useCallback(() => {
    void chat.continueReply().then((result) => {
      if (result === 'consent') setWaiting({ kind: 'continue' })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat])

  // Reworded about what is on screen now, as a newly typed message would be.
  const editContext = activeView?.context ?? null
  const editMessage = useCallback((messageId: string, message: string, context: ChatContext | null = editContext) => {
    void chat.edit(messageId, message, context).then((result) => {
      if (result === 'consent') setWaiting({ kind: 'edit', messageId, message, context })
      else if (result === 'failed') toast.error(t('ai:chat.redoFailed'))
    })
  }, [chat, editContext])

  const newChat = useCallback(() => { chat.reset(); focusInput() }, [chat, focusInput])

  // A prefill from the reading pane populates the input field, ensures the view chip is attached, and moves the caret to the end.
  const [seenPrefillKey, setSeenPrefillKey] = useState<number | null>(null)
  const prefillKey = prefill?.key ?? null
  if (prefill && prefillKey !== null && prefillKey !== seenPrefillKey) {
    setSeenPrefillKey(prefillKey)
    setDismissed(null)
    setRestore({ text: prefill.text, key: prefill.key })
  }
  useEffect(() => {
    if (prefillKey !== null) onPrefillConsumed?.(prefillKey)
  }, [onPrefillConsumed, prefillKey])
  useEffect(() => {
    if (!input || prefillKey === null) return
    const frame = requestAnimationFrame(() => {
      input.focus({ preventScroll: true })
      const end = input.value.length
      input.setSelectionRange?.(end, end)
    })
    return () => cancelAnimationFrame(frame)
  }, [input, prefillKey])

  // A suggestion or menu action is consumed once: sent immediately when idle, or prefilled into the input if busy.
  const asked = useRef<number | null>(null)
  const [seenBusyAskKey, setSeenBusyAskKey] = useState<number | null>(null)
  const askKey = ask?.key ?? null
  const askMessage = ask?.message ?? ''
  const askContext = ask?.context !== undefined ? ask.context : (activeView?.context ?? null)
  if (askKey !== null && askKey !== seenBusyAskKey && chat.busy) {
    setSeenBusyAskKey(askKey)
    if (askMessage.trim()) setRestore({ text: askMessage, key: askKey })
  }
  useEffect(() => {
    if (askKey === null || asked.current === askKey) return
    asked.current = askKey
    onAskConsumed?.(askKey)
    if (!chat.busy) {
      send(askMessage, askContext)
    } else if (askMessage.trim()) {
      focusInput()
    }
  }, [askKey, askMessage, askContext, chat.busy, focusInput, onAskConsumed, send])

  const pendingId = chat.pending?.requestId ?? null
  useEffect(() => {
    const card = pendingId ? document.querySelector(WAITING_CARD) : null
    const root = scroller()
    if (!card || !root || typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(([entry]) => setCardShown(entry.isIntersecting), { root, threshold: 0.5 })
    observer.observe(card)
    return () => { observer.disconnect(); setCardShown(false) }
  }, [pendingId, scroller])

  const openSettings = useCallback(() => requestSettings({ section: 'ai' }), [])

  const env = useMemo<ChatEnv>(() => ({
    client, onOpenEmail, onOpenDraft, onOpenContact, accounts, folders, onOpenFolder: (folder) => onSelectMailbox({ kind: 'folder', folder }),
    respond: (approved, options) => { void chat.respond(approved, options) }, retry,
    newChat, openSettings,
    regenerate, continueReply, onEdit: editMessage,
    focusInput, undone: chat.undone, markUndone: chat.markUndone,
  }), [accounts, chat, client, continueReply, editMessage, focusInput, folders, newChat, onOpenContact, onOpenDraft, onOpenEmail, onSelectMailbox, openSettings, regenerate, retry])

  // Esc anywhere in the island stops a reply; the mail behind it stays as it is (the workbench leaves Esc from here alone).
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape' && !event.defaultPrevented && chat.busy) chat.stop()
  }

  return (
    <Island
      data-slot="assistant-island"
      data-overlay={overlay || undefined}
      aria-label={t('ai:island.title')}
      role="complementary"
      onKeyDown={onKeyDown}
      style={{ width: shown }}
      className={cn(
        'flex-none overflow-visible',
        overlay ? 'absolute top-0 right-2 bottom-2 z-40 shadow-xl' : 'ml-2',
        !reduced && 'animate-in fade-in-0 slide-in-from-right-4 duration-(--motion-view) ease-(--ease-out-soft)',
      )}
    >
      {!overlay && (
        <WidthHandle
          width={shown}
          onResize={(value) => setDragWidth({ from: width, value })}
          onCommit={onWidthCommit}
        />
      )}
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-[inherit]">
        <div className="flex shrink-0 items-center gap-1 py-2 pr-2 pl-4">
          <AiMark className="size-4" />
          <h2 className="min-w-0 flex-1 truncate pl-1 text-sm font-medium">{t('ai:island.title')}</h2>
          <IconButton label={t('ai:chat.newConversation')} size="icon-lg" onClick={newChat}>
            <HugeiconsIcon icon={ChatAdd01Icon} aria-hidden strokeWidth={2} />
          </IconButton>
          <ChatHistory client={client} chat={chat} onStartOver={newChat} />
          <IconButton label={t('ai:island.close')} size="icon-lg" onClick={onClose}>
            <HugeiconsIcon icon={Cancel01Icon} aria-hidden strokeWidth={2} />
          </IconButton>
        </div>
        {allAccountScope && <p className="px-4 pb-2 text-xs text-muted-foreground">{t('now:assistantAllAccounts')}</p>}
        <div ref={attach} onScroll={onScroll} onWheel={onWheel} data-slot="chat-scroller" className="relative min-h-0 flex-1 overflow-y-auto [overflow-anchor:none]">
          {messages.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 px-8 text-center text-sm text-muted-foreground">
              <AiMark className="size-6" />
              <p>{t('ai:island.empty')}</p>
            </div>
          ) : (
            <div className="px-4 pt-2 pb-4">
              <div key={viewKeyOfChat} className={cn(viewKeyOfChat > 0 && !reduced && 'animate-now-text-in')}>
                <ChatEnvContext value={env}>
                  <ChatMessages messages={messages} />
                </ChatEnvContext>
              </div>
            </div>
          )}
        </div>
        <div className="relative shrink-0 px-3 pb-3">
          <div className="pointer-events-none absolute inset-x-0 -top-10 flex flex-wrap items-end justify-center gap-2 px-3 empty:hidden">
            {chat.pending && !cardShown && (
              <Pill onClick={() => document.querySelector(WAITING_CARD)?.scrollIntoView({ block: 'center', behavior: reduced ? 'auto' : 'smooth' })}>
                <span className="size-1.5 rounded-full bg-amber-500" aria-hidden />
                {t('ai:chat.confirmWaiting')}
              </Pill>
            )}
            {!chat.pending && !atBottom && messages.length > 0 && (
              <Pill onClick={() => scrollToBottom()}>
                <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden strokeWidth={2} className="size-3.5" />
                {t('ai:chat.backToBottom')}
              </Pill>
            )}
          </div>
          {activeView && (
            <div data-slot="assistant-view" className="mb-2 flex min-w-0 items-center gap-1.5 rounded-full bg-muted/60 py-1 pr-1 pl-2.5 text-xs text-muted-foreground">
              <HugeiconsIcon icon={VIEW_ICON[activeView.context.type]} aria-hidden strokeWidth={2} className="size-3.5 shrink-0" />
              <span className="min-w-0 flex-1 truncate" title={activeView.label}>{activeView.label}</span>
              <IconButton label={t('ai:island.dropView')} size="icon-xs" className="rounded-full" onClick={() => setDismissed(key)}>
                <HugeiconsIcon icon={Cancel01Icon} aria-hidden strokeWidth={2} />
              </IconButton>
            </div>
          )}
          <ChatInput
            working={chat.busy}
            onSend={(message) => send(message, activeView?.context ?? null)}
            onStop={chat.stop}
            onEscape={() => undefined}
            inputRef={setInput}
            placeholder={placeholder(activeView)}
            restore={restore}
            mentionSources={mentionSources}
            onReportFailure={reportFailureTo(client)}
          />
          {!chat.toolsAvailable && <p className="px-3 pt-2 text-xs text-muted-foreground">{t('ai:chat.noTools')}</p>}
        </div>
      </div>
      <AiConsentDialog
        client={client}
        service={service}
        open={waiting !== null}
        onOpenChange={(open) => {
          if (open) return
          const asked = waiting
          setWaiting(null)
          queueMicrotask(() => {
            const agreed = granted.current
            granted.current = false
            if (asked?.kind === 'send' && !agreed) setRestore({ text: asked.message, key: Date.now() })
          })
        }}
        onGranted={() => {
          granted.current = true
          const asked = waiting
          if (asked?.kind === 'send') send(asked.message, asked.context)
          else if (asked?.kind === 'retry') retry()
          else if (asked?.kind === 'regenerate') regenerate()
          else if (asked?.kind === 'continue') continueReply()
          else if (asked?.kind === 'edit') editMessage(asked.messageId, asked.message, asked.context)
        }}
      />
    </Island>
  )
}
