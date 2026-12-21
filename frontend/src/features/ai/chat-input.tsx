import { useEffect, useId, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowUp02Icon, StopIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { UiArea } from '@/generated/accounts'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'
import { applyMention, buildMentionCandidates, detectActiveMention, mentionOptionId, type ChatMentionSources, type MentionCandidate } from './chat-mention-utils'
import { ChatMentionsPopover } from './chat-mentions'
import { useDocumentVisible } from './use-document-visible'

/** Taller than this (`max-h-36` = `9rem`, about six lines) and the field scrolls inside. */
const MAX_HEIGHT_REM = 9

function maxFieldHeight() {
  return MAX_HEIGHT_REM * (parseFloat(getComputedStyle(document.documentElement).fontSize) || 16)
}

/** Enter that is really part of typing (IME composition) must not send. */
const composing = (event: KeyboardEvent) => event.nativeEvent.isComposing || event.keyCode === 229

/**
 * The assistant's input (ai-chat-ui.md 4.3): a one-line capsule that grows to about six lines.
 * Enter sends, Shift+Enter breaks the line, composing text never sends. One round button is "send"
 * with something typed and "stop" while a reply is on its way; the two cross-fade in place at the same
 * size. Focus draws a 1px AI gradient border; while `working` the border drifts and a faint glow sits
 * behind it (only then; still when the window is hidden or motion is reduced).
 * The field stays focusable while a reply runs, but ignores typing: stopping with Esc must keep working.
 */
export function ChatInput({ working, onSend, onStop, onEscape, inputRef, placeholder, restore, mentionSources, onReportFailure, onMentionOpenChange, className }: {
  working: boolean
  /** Receives the trimmed text; the field clears at once. */
  onSend: (text: string) => void
  onStop: () => void
  /** Esc with nothing to stop. */
  onEscape: () => void
  inputRef?: Ref<HTMLTextAreaElement>
  placeholder?: string
  /** Puts words back into the field (a message that could not be sent yet); a new `key` is a new request. */
  restore?: { text: string; key: number } | null
  /** Optional local mention sources (contacts, emails, folders, tags) for `@` lookup. */
  mentionSources?: ChatMentionSources
  onReportFailure?: (area: UiArea) => void
  /** Fires whenever the `@` mention popover opens or closes. */
  onMentionOpenChange?: (open: boolean) => void
  className?: string
}) {
  useTranslation()
  const reduced = usePrefersReducedMotion()
  const visible = useDocumentVisible()
  const [text, setText] = useState(() => restore?.text ?? '')
  const [caret, setCaret] = useState(() => (restore?.text ?? '').length)
  const [dismissedAt, setDismissedAt] = useState<number | null>(null)
  const [mentionIndex, setMentionIndex] = useState(0)
  const pendingCaret = useRef<number | null>(null)
  const listboxId = useId()
  const field = useRef<HTMLTextAreaElement | null>(null)
  const canSend = !working && text.trim() !== ''

  // The caller's ref points at the field itself.
  useImperativeHandle(inputRef, () => field.current as HTMLTextAreaElement, [])

  // Words handed back (a message that could not be sent yet) are taken in once per request.
  const [seen, setSeen] = useState(restore)
  if (restore !== seen) {
    setSeen(restore)
    if (restore) {
      setText(restore.text)
      setCaret(restore.text.length)
      setDismissedAt(null)
    }
  }

  const activeMention = useMemo(
    () => (!working && mentionSources ? detectActiveMention(text, caret) : null),
    [working, mentionSources, text, caret],
  )
  const mentionCandidates = useMemo(
    () => (activeMention && mentionSources && dismissedAt !== activeMention.start
      ? buildMentionCandidates(activeMention.query, mentionSources)
      : []),
    [activeMention, mentionSources, dismissedAt],
  )
  const mentionOpen = mentionCandidates.length > 0
  const safeMentionIndex = mentionOpen ? Math.min(mentionIndex, mentionCandidates.length - 1) : 0

  useEffect(() => {
    onMentionOpenChange?.(mentionOpen)
  }, [mentionOpen, onMentionOpenChange])

  const selectMention = (item: MentionCandidate) => {
    if (!activeMention) return
    const next = applyMention(text, activeMention, item.insertText)
    pendingCaret.current = next.caret
    setText(next.text)
    setCaret(next.caret)
    setDismissedAt(null)
    setMentionIndex(0)
  }

  // Restore focus and caret after React commits the updated textarea value.
  useLayoutEffect(() => {
    const targetCaret = pendingCaret.current
    if (targetCaret === null) return
    pendingCaret.current = null
    const el = field.current
    if (!el) return
    el.focus()
    el.setSelectionRange(targetCaret, targetCaret)
  }, [text])

  // Fit the height to the text. Setting the old pixel height back before the new one lets it ease between them.
  useLayoutEffect(() => {
    const element = field.current
    if (!element) return
    const maxHeight = maxFieldHeight()
    const before = element.offsetHeight
    element.style.height = 'auto'
    const next = Math.min(element.scrollHeight, maxHeight)
    if (before > 0) element.style.height = `${before}px`
    void element.offsetHeight
    element.style.height = `${next}px`
    element.style.overflowY = element.scrollHeight > maxHeight ? 'auto' : 'hidden'
  }, [text])

  // Re-fit an already-mounted input when the root interface font size changes in Settings.
  useLayoutEffect(() => {
    let fontSize = document.documentElement.style.fontSize
    const observer = new MutationObserver(() => {
      const nextFontSize = document.documentElement.style.fontSize
      if (nextFontSize === fontSize) return
      fontSize = nextFontSize
      const element = field.current
      if (!element) return
      const maxHeight = maxFieldHeight()
      element.style.height = 'auto'
      const next = Math.min(element.scrollHeight, maxHeight)
      element.style.height = `${next}px`
      element.style.overflowY = element.scrollHeight > maxHeight ? 'auto' : 'hidden'
    })
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
    return () => observer.disconnect()
  }, [])

  const submit = () => {
    if (!canSend) return
    const message = text.trim()
    setText('')
    setCaret(0)
    setDismissedAt(null)
    setMentionIndex(0)
    onSend(message)
  }
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (mentionOpen && !composing(event)) {
      if (event.key === 'ArrowDown') {
        event.preventDefault()
        event.stopPropagation()
        setMentionIndex((index) => (index + 1) % mentionCandidates.length)
        return
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault()
        event.stopPropagation()
        setMentionIndex((index) => (index - 1 + mentionCandidates.length) % mentionCandidates.length)
        return
      }
      if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault()
        event.stopPropagation()
        const picked = mentionCandidates[safeMentionIndex]
        if (picked) selectMention(picked)
        return
      }
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        setDismissedAt(activeMention?.start ?? null)
        return
      }
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey && !composing(event)) {
      event.preventDefault()
      submit()
    } else if (event.key === 'Escape' && !composing(event)) {
      event.preventDefault()
      event.stopPropagation()
      if (working) onStop()
      else onEscape()
    }
  }
  const fade = reduced ? 'duration-100' : 'duration-150'
  return (
    <div data-slot="chat-input" data-working={working} className={cn('group/chat-input relative isolate rounded-[1.375rem]', className)}>
      {mentionOpen && (
        <ChatMentionsPopover
          listboxId={listboxId}
          items={mentionCandidates}
          activeIndex={safeMentionIndex}
          onHover={setMentionIndex}
          onSelect={selectMention}
          onReportFailure={onReportFailure}
          resetKey={activeMention ? `${activeMention.start}:${activeMention.query}` : ''}
        />
      )}
      {/* Behind everything: a faint, fixed blur of the gradient that only fades in while working. */}
      <div aria-hidden className={cn('ai-glow absolute -inset-0.5 -z-10 rounded-[inherit] opacity-0 transition-opacity', fade, working && 'opacity-[0.28]')} />
      <div className="relative rounded-[inherit] bg-background shadow-xs ring-1 ring-foreground/10 dark:bg-card">
        <textarea
          ref={field}
          rows={1}
          value={text}
          readOnly={working}
          aria-label={placeholder ?? t('ai:chat.placeholder')}
          aria-expanded={mentionSources ? mentionOpen : undefined}
          aria-controls={mentionOpen ? listboxId : undefined}
          aria-activedescendant={mentionOpen ? mentionOptionId(listboxId, safeMentionIndex) : undefined}
          placeholder={placeholder ?? t('ai:chat.placeholder')}
          onChange={(event) => {
            if (working) return
            const nextValue = event.target.value
            const nextCaret = event.target.selectionStart ?? nextValue.length
            setText(nextValue)
            setCaret(nextCaret)
            setMentionIndex(0)
            if (dismissedAt !== null) {
              const detected = detectActiveMention(nextValue, nextCaret)
              if (!detected || detected.start !== dismissedAt) setDismissedAt(null)
            }
          }}
          onSelect={(event) => {
            const nextCaret = event.currentTarget.selectionStart ?? text.length
            setCaret(nextCaret)
          }}
          onBlur={() => {
            if (activeMention) setDismissedAt(activeMention.start)
          }}
          onKeyDown={onKeyDown}
          className={cn(
            'block max-h-36 min-h-11 w-full resize-none bg-transparent py-2.75 pr-13 pl-4 text-[0.9375rem] leading-[1.375rem] outline-none placeholder:text-muted-foreground',
            !reduced && 'transition-[height] duration-200 ease-(--ease-out-soft)',
            working && 'text-muted-foreground',
          )}
        />
        <button
          type="button"
          aria-label={working ? t('ai:chat.stop') : t('ai:chat.send')}
          aria-disabled={!working && !canSend}
          onClick={() => (working ? onStop() : submit())}
          className={cn(
            'absolute right-1.5 bottom-1.5 flex size-8 items-center justify-center rounded-full bg-foreground text-background outline-none transition-opacity focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background',
            fade,
            !working && !canSend && 'opacity-30',
          )}
        >
          {/* Both icons stay mounted and trade places, so the button never changes size. */}
          <HugeiconsIcon icon={ArrowUp02Icon} aria-hidden strokeWidth={2.5} className={cn('absolute size-4 transition-opacity', fade, working ? 'opacity-0' : 'opacity-100')} />
          <HugeiconsIcon icon={StopIcon} aria-hidden strokeWidth={2.5} className={cn('absolute size-3.5 transition-opacity', fade, working ? 'opacity-100' : 'opacity-0')} />
        </button>
        {/* The gradient edge: on while focused or working. Under reduced motion it stays still. */}
        <div
          aria-hidden
          data-slot="ai-border"
          data-flow={working && !reduced && visible}
          className={cn('ai-border pointer-events-none absolute inset-0 rounded-[inherit] opacity-0 transition-opacity group-focus-within/chat-input:opacity-100', fade, working && 'opacity-100')}
        />
      </div>
    </div>
  )
}
