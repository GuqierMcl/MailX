import { errorText } from '@/i18n/errors'
import { i18n, t } from '@/i18n'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import type { Account, ComposeOpenMode, OutboxChanged } from '@/generated/accounts'
import type { ComposePrefill } from '@/features/mail/mailto'
import { toast } from '@/components/ui/toast'
import { formatFullTime } from '@/features/mail/format'
import { supports } from '@/lib/host'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { randomUuid } from '@/lib/uuid'
import { canSend } from '@/features/accounts/account-status'
import { composeKeys } from '@/lib/query-client'
import { reasonText, visibleOutbox } from './outbox-text'
import type { InlineComposer } from './use-inline-composer'

export function useDrafts(client: MailxClient) {
  return useQuery({ queryKey: composeKeys.drafts(), queryFn: () => client.listDrafts() })
}

/** Unfinished sends only (queued, sending, failed, unsettled unknown), minus failures already re-sent. */
export function useOutbox(client: MailxClient) {
  return useQuery({
    queryKey: composeKeys.outbox(),
    queryFn: async () => visibleOutbox(await client.listOutbox()),
  })
}

/** How one open was asked for. `flip`: Shift-click, so this once the other place than the setting. `accountId`: override the sender account. `externalSender`: external OS `mailto:` launch that resolves sender globally rather than from the current folder/profile. `quotedText`: reply quoting only this selected excerpt. */
export type OpenIntent = { flip?: boolean; accountId?: string; prefill?: Partial<ComposePrefill>; externalSender?: boolean; quotedText?: string }

/**
 * The intent of a click: Shift with the mouse flips the open mode (sending.md
 * section 17.7). Keyboard activation (`detail` 0) and shortcuts follow the setting.
 */
export function openIntent(event?: { shiftKey?: boolean; detail?: number } | null): OpenIntent | undefined {
  return event?.shiftKey && (event.detail ?? 0) > 0 ? { flip: true } : undefined
}

/**
 * Resolves the effective composer open mode for the current host:
 * self-hosted Web has no separate OS windows, so `'window'` maps to `'floating'`.
 */
export function resolveComposeOpenMode(
  mode: ComposeOpenMode,
  hasWindowChrome = supports('windowChrome'),
): ComposeOpenMode {
  if (!hasWindowChrome && mode === 'window') return 'floating'
  return mode
}

/**
 * Shift-click one-off override for composer opening (sending.md section 17.7):
 * - Web (`!hasWindowChrome`): flips `'floating' <-> 'inline'`.
 * - Desktop (`hasWindowChrome`): `'window'` flips to `'floating'`; `'floating'` and `'inline'` flip to `'window'`.
 */
export function flipComposeOpenMode(
  mode: ComposeOpenMode,
  hasWindowChrome = supports('windowChrome'),
): ComposeOpenMode {
  const effective = resolveComposeOpenMode(mode, hasWindowChrome)
  if (!hasWindowChrome) return effective === 'inline' ? 'floating' : 'inline'
  return effective === 'window' ? 'floating' : 'window'
}

function notifyNoSendableAccount(accounts: readonly Account[], externalSender: boolean) {
  if (externalSender) {
    toast.error(t('mail:noSendableAccountForMailto'))
  } else if (!accounts.some((account) => account.authentication.kind !== 'local')) {
    toast.error(t('mail:noAccountForCompose'))
  } else {
    toast.error(t('mail:noSendableAccountForCompose'))
  }
}

/**
 * Creating drafts and opening them where the setting says (main window only):
 * a composer window, a floating in-app composer, or the inline composer in the
 * reader (sending.md section 17.7). `bodyNotCached` is the core asking for the
 * original's body first: fetch it with the existing body download, then try once more.
 */
export function useComposeActions(
  client: MailxClient,
  accounts: Account[],
  contextAccountId: string | null,
  { mode, inline, onChooseSender, accountsLoaded = true }: {
    mode: ComposeOpenMode
    inline: InlineComposer
    onChooseSender?: (intent?: OpenIntent) => void
    accountsLoaded?: boolean
  },
) {
  const queryClient = useQueryClient()
  const [busy, setBusy] = useState(false)
  const busyRef = useRef(false)
  const place = useCallback((intent?: OpenIntent): ComposeOpenMode => {
    const hasChrome = supports('windowChrome')
    return intent?.flip ? flipComposeOpenMode(mode, hasChrome) : resolveComposeOpenMode(mode, hasChrome)
  }, [mode])

  const exclusive = useCallback(async (where: ComposeOpenMode, step: () => Promise<void>) => {
    if (busyRef.current) return
    busyRef.current = true
    setBusy(true)
    try {
      await step()
    } catch (cause) {
      toast.error(where === 'window' ? t('composer:toast.openFailed') : t('mail:inlineComposeOpenFailed'), { description: errorText(cause) })
    } finally {
      busyRef.current = false
      setBusy(false)
    }
  }, [])

  // `fresh`: the draft is created for this composer, so closing it unsaved deletes it.
  // Inline / floating, the current draft is saved first; a failed save keeps it and opens nothing.
  const run = useCallback((create: () => Promise<string | null>, intent?: OpenIntent) => {
    const where = place(intent)
    return exclusive(where, async () => {
      if (where === 'inline' || where === 'floating') {
        if (!(await inline.leave())) return
        const id = await create()
        if (!id) return
        inline.show(id, true, where)
      } else {
        const id = await create()
        if (!id) return
        await client.openComposer(id, true)
      }
      void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
    })
  }, [client, exclusive, inline, place, queryClient])

  const createDraftGuarded = useCallback(async (
    accountId: string | null,
    intent?: OpenIntent,
  ): Promise<string | null> => {
    try {
      const draft = await client.createDraft({
        accountId,
        to: intent?.prefill?.to ?? [],
        cc: intent?.prefill?.cc ?? [],
        bcc: intent?.prefill?.bcc ?? [],
        subject: intent?.prefill?.subject ?? '',
        bodyHtml: intent?.prefill?.bodyHtml ?? '',
        clientMutationId: randomUuid(),
      })
      return draft.id
    } catch (cause) {
      // Only treat `notFound` from `createDraft` as "no sendable account" when
      // no explicit account was requested (or no sendable account is known).
      if (clientFailureCode(cause) === 'notFound' && (accountId === null || !accounts.some(canSend))) {
        notifyNoSendableAccount(accounts, Boolean(intent?.externalSender))
        return null
      }
      throw cause
    }
  }, [accounts, client])

  const compose = useCallback((intent?: OpenIntent) => {
    if (accountsLoaded && !accounts.some(canSend)) {
      notifyNoSendableAccount(accounts, Boolean(intent?.externalSender))
      return Promise.resolve()
    }
    if (intent?.externalSender) {
      return run(() => createDraftGuarded(null, intent), intent)
    }
    // A receive-only mailbox (POP3 without SMTP, or the local container) cannot send.
    const requested = intent?.accountId ?? contextAccountId
    const known = requested && accounts.some((account) => account.id === requested && canSend(account)) ? requested : null
    if (known === null && onChooseSender) {
      onChooseSender(intent)
      return Promise.resolve()
    }
    return run(() => createDraftGuarded(known, intent), intent)
  }, [accounts, accountsLoaded, contextAccountId, createDraftGuarded, onChooseSender, run])

  const respond = useCallback((emailId: string, kind: 'reply' | 'replyAll' | 'forward' | 'editAsNew', intent?: OpenIntent) => {
    if (accountsLoaded && !accounts.some(canSend)) {
      notifyNoSendableAccount(accounts, false)
      return Promise.resolve()
    }
    return run(async () => {
      const request = {
        emailId,
        // `new` on this endpoint means "edit the message as a brand-new mail".
        kind: kind === 'editAsNew' ? 'new' as const : kind,
        clientMutationId: randomUuid(),
        ...(intent?.quotedText ? { quotedText: intent.quotedText } : {}),
      }
      try {
        return (await client.createDraftFrom(request)).id
      } catch (cause) {
        if (clientFailureCode(cause) !== 'bodyNotCached') throw cause
        const fetched = await client.fetchBody(emailId)
        if (fetched.summary.bodyState !== 'ready') throw cause
        return (await client.createDraftFrom(request)).id
      }
    }, intent)
  }, [accounts, accountsLoaded, client, run])

  // One draft is edited in one place: a draft open in the main window moves to its
  // window, and a draft that has a window is brought forward there instead of opening in-window.
  const openDraft = useCallback((draftId: string, intent?: OpenIntent) => {
    const where = place(intent)
    return exclusive(where, async () => {
      if (where === 'window') {
        if (inline.draftId() === draftId) await inline.popOut()
        else await client.openComposer(draftId, false)
        return
      }
      if (inline.draftId() === draftId) {
        if (inline.current?.surface === where) inline.reveal()
        else await inline.switchSurface(where)
        return
      }
      if (await client.focusComposer(draftId)) return
      if (!(await inline.leave())) return
      inline.show(draftId, false, where)
    })
  }, [client, exclusive, inline, place])

  return { busy, compose, respond, openDraft }
}

/**
 * Keeps the drafts and outbox queries live and tells the user what happened to a
 * send (sending.md section 6). `onOpenOutbox` selects an item in the outbox view.
 */
export function useComposeEvents(
  client: MailxClient,
  onOpenOutbox: (outboxId: string, accountId: string) => void,
  /**
   * `onChange` sees every outbox event; `onReopen` opens a draft whose send was undone
   * (where the open-mode setting says; a composer window when absent).
   */
  opts: { onChange?: (change: OutboxChanged) => void; onReopen?: (draftId: string) => Promise<void> } = {},
) {
  const queryClient = useQueryClient()
  const open = useRef(onOpenOutbox)
  useEffect(() => { open.current = onOpenOutbox })
  const changed = useRef(opts.onChange)
  useEffect(() => { changed.current = opts.onChange })
  const reopen = useRef(opts.onReopen)
  useEffect(() => { reopen.current = opts.onReopen })
  const undoToasts = useRef(new Map<string, string>())
  const undoCountdowns = useRef(new Map<string, ReturnType<typeof setInterval>>())

  useEffect(() => {
    let alive = true
    const seenSeq = new Map<string, number>()
    const nextSeq = (outboxId: string) => {
      const seq = (seenSeq.get(outboxId) ?? 0) + 1
      seenSeq.set(outboxId, seq)
      return seq
    }
    const stopCountdown = (outboxId: string) => {
      const timer = undoCountdowns.current.get(outboxId)
      if (timer !== undefined) clearInterval(timer)
      undoCountdowns.current.delete(outboxId)
    }
    const forget = (outboxId: string) => {
      stopCountdown(outboxId)
      const id = undoToasts.current.get(outboxId)
      if (id) toast.close(id)
      undoToasts.current.delete(outboxId)
    }

    const offDrafts = client.onDrafts((change) => {
      void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
      // A deleted draft takes its failed sends out of the outbox with it.
      if (change.change === 'deleted') void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
    })
    const offOutbox = client.onOutbox((change: OutboxChanged) => {
      const seq = nextSeq(change.outboxId)
      void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
      void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
      changed.current?.(change)
      if (change.state === 'queued' && change.attempts === 0) {
        // Just queued: say when it goes out, with a way back.
        void client.getOutbox(change.outboxId).then((item) => {
          if (!alive || seenSeq.get(change.outboxId) !== seq || item.state !== 'queued') return
          if (new Date(item.updatedAt).getTime() > new Date(item.firstQueuedAt).getTime()) return
          if (item.scheduledAt !== null) {
            toast.success(t('composer:toast.scheduled', { date: formatFullTime(item.scheduledAt) }), {
              action: { label: t('composer:action.view'), onClick: () => open.current(item.id, item.accountId) },
            })
            return
          }
          // No undo window (the default) means nothing to announce beyond "正在发送".
          if (new Date(item.notBefore).getTime() - new Date(item.firstQueuedAt).getTime() < 1000) return
          const sendAt = new Date(item.notBefore).getTime()
          const remainingMs = sendAt - Date.now()
          const seconds = Math.ceil(remainingMs / 1000)
          if (seconds <= 0) return
          forget(item.id)
          const lng = i18n.language
          const toastId = toast.info(t('composer:toast.sendAfter', { count: seconds, lng }), {
            timeout: remainingMs,
            action: { label: t('composer:action.undo', { lng }), onClick: () => void undo(item.id, item.draftId) },
          })
          undoToasts.current.set(item.id, toastId)
          // The number counts down to the instant the queue actually sends at. It is read
          // from the clock instead of the toast's dismissal timer, which pauses while hovered.
          let shown = seconds
          const timer = setInterval(() => {
            const remaining = Math.ceil((sendAt - Date.now()) / 1000)
            if (remaining <= 0) {
              stopCountdown(item.id)
              return
            }
            if (remaining === shown) return
            shown = remaining
            toast.update(toastId, t('composer:toast.sendAfter', { count: remaining, lng }))
          }, 250)
          undoCountdowns.current.set(item.id, timer)
        }, () => undefined)
        return
      }
      forget(change.outboxId)
      if (change.state === 'sending') toast.info(t('composer:send.sending'), { timeout: 2000 })
      else if (change.state === 'accepted') toast.success(t('composer:toast.sent'))
      else if (change.state === 'failed') {
        toast.error(t('composer:toast.sendFailed', { reason: reasonText(change.errorReason) }), { action: { label: t('composer:action.view'), onClick: () => open.current(change.outboxId, change.accountId) } })
      } else if (change.state === 'unknown') {
        toast.error(t('composer:toast.unknown'), { action: { label: t('composer:action.view'), onClick: () => open.current(change.outboxId, change.accountId) } })
      }
    })

    async function undo(outboxId: string, draftId: string | null) {
      try {
        await client.cancelOutbox(outboxId)
        if (draftId) await (reopen.current ? reopen.current(draftId) : client.openComposer(draftId))
      } catch (cause) {
        if (clientFailureCode(cause) === 'alreadySending') toast.error(t('composer:detail.alreadySending'))
        else toast.error(t('composer:toast.undoFailed'), { description: errorText(cause) })
      }
    }

    const toasts = undoToasts.current
    const countdowns = undoCountdowns.current
    return () => {
      alive = false
      seenSeq.clear()
      offDrafts()
      offOutbox()
      toasts.forEach((id) => toast.close(id))
      toasts.clear()
      countdowns.forEach((timer) => clearInterval(timer))
      countdowns.clear()
    }
  }, [client, queryClient])
}
