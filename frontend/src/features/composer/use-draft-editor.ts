import { useCallback, useEffect, useRef, useState } from 'react'
import type { Draft, DraftAttachmentSummary, DraftKind, DraftOrigin, DraftTemplateRecipients, InlineImage } from '@/generated/accounts'
import { transport } from '@/lib/host'
import { clientFailure, clientFailureCode, type MailxClient, type ClientFailure } from '@/lib/mailx-client'
import { recipientsFromAddresses, toMailAddresses, type Recipient } from './address-parse'
import { draftHtmlIsEmpty, draftIsUntouched, mergeDraftSignature } from './draft-html'
import { normalizeThreadSubject } from '@/features/mail/format'

/** Typing pauses this long before the draft is written. */
export const AUTOSAVE_DELAY_MS = 1000
/** How long closing waits for the last write. */
export const FLUSH_LIMIT_MS = 2000

const COMPOUND_ARCHIVE_SUFFIX = /^(.+)\.(tar\.(?:gz|bz2|xz|zst))$/i
const DOT_ONLY_COMPOUND_ARCHIVE = /^\.+tar\.(?:gz|bz2|xz|zst)$/i

/**
 * Derives a default subject from a regular attachment file name by taking its
 * basename and stripping either a compound archive extension (`.tar.gz`,
 * `.tar.bz2`, `.tar.xz`, `.tar.zst`) or the final single extension. Leading-dot
 * filenames like `.env` and dot-only stems like `.tar.gz` or `..pdf` are kept intact.
 */
export function subjectFromAttachmentName(fileName: string): string {
  const base = fileName.trim().split(/[/\\]/).pop()?.trim() ?? ''
  if (!base || DOT_ONLY_COMPOUND_ARCHIVE.test(base)) return base
  const compound = COMPOUND_ARCHIVE_SUFFIX.exec(base)
  if (compound) {
    const stem = compound[1].trim()
    if (stem && !/^\.+$/.test(stem)) return stem
  }
  const dot = base.lastIndexOf('.')
  if (dot > 0) {
    const stem = base.slice(0, dot).trim()
    if (stem && !/^\.+$/.test(stem)) return stem
  }
  return base
}

export type EditorFields = {
  accountId: string
  /** The sending address; `null` is the account's primary address. */
  senderAddress: string | null
  to: Recipient[]
  cc: Recipient[]
  bcc: Recipient[]
  subject: string
  bodyHtml: string
}

/**
 * What the footer says. `idle` shows nothing: a draft that was just opened, or one that is blank again
 * (a blank draft is not kept). `saving` only appears for saves slower than `SAVING_INDICATOR_DELAY_MS`.
 */
export type SaveStatus = 'idle' | 'saving' | 'saved' | 'failed'

export const SAVING_INDICATOR_DELAY_MS = 400

/** Why the editor cannot be used: the draft is not there, or something else broke. */
export type EditorProblem = ClientFailure

function fieldsOf(draft: Draft): EditorFields {
  return {
    accountId: draft.accountId,
    senderAddress: draft.senderAddress,
    to: recipientsFromAddresses(draft.to),
    cc: recipientsFromAddresses(draft.cc),
    bcc: recipientsFromAddresses(draft.bcc),
    subject: draft.subject,
    bodyHtml: draft.bodyHtml,
  }
}

function applyTemplateFields(draft: Draft, before: EditorFields | null, current: EditorFields): EditorFields {
  const next = { ...fieldsOf(draft), accountId: current.accountId, senderAddress: current.senderAddress }
  if (transport !== 'http' || !before || before === current) return next
  if (current.subject !== before.subject) next.subject = current.subject
  if (current.bodyHtml !== before.bodyHtml) next.bodyHtml = current.bodyHtml

  // Core has already replaced the old template recipients. Replay only local
  // additions, removals and moves, matching addresses across all three rows.
  const rows = ['to', 'cc', 'bcc'] as const
  const address = (item: Recipient) => item.address.trim().toLowerCase()
  const addedAddresses = new Set<string>()
  const additions: Record<typeof rows[number], Recipient[]> = { to: [], cc: [], bcc: [] }
  for (const row of rows) {
    if (before[row] === current[row]) continue
    const removed = new Map(before[row].map((item) => [address(item), item]))
    const renamed = new Map<string, Recipient>()
    for (const item of current[row]) {
      const key = address(item)
      const prior = removed.get(key)
      if (!prior) {
        addedAddresses.add(key)
        additions[row].push(item)
      } else if (prior.name !== item.name || prior.address !== item.address) renamed.set(key, item)
      removed.delete(key)
    }
    next[row] = next[row].filter((item) => !removed.has(address(item))).map((item) => renamed.get(address(item)) ?? item)
  }
  for (const row of rows) {
    // A new Bcc must not revive a public address from the old template.
    next[row] = next[row].filter((item) => !addedAddresses.has(address(item))).concat(additions[row])
  }
  return next
}

export function fieldsAreEmpty(fields: EditorFields) {
  return fields.to.length + fields.cc.length + fields.bcc.length === 0 && !fields.subject.trim() && draftHtmlIsEmpty(fields.bodyHtml)
}

/** The template last applied, the fingerprint of what the app made, and the addresses the template added. */
export type TemplateStamp = {
  templateId: string | null
  fingerprint: string | null
  recipients?: DraftTemplateRecipients
}

const EMPTY_TEMPLATE_RECIPIENTS: DraftTemplateRecipients = { to: [], cc: [], bcc: [] }

function templateRecipientsOf(stamp: TemplateStamp): DraftTemplateRecipients {
  return stamp.recipients ?? EMPTY_TEMPLATE_RECIPIENTS
}

export function countActiveTemplateRecipients(fields: Pick<EditorFields, 'to' | 'cc' | 'bcc'>, recipients: DraftTemplateRecipients = EMPTY_TEMPLATE_RECIPIENTS): number {
  const countRow = (list: readonly Recipient[], owned: readonly string[]) =>
    owned.length === 0 ? 0 : owned.filter((addr) => list.some((item) => item.valid && item.address.trim().toLowerCase() === addr)).length
  return countRow(fields.to, recipients.to) + countRow(fields.cc, recipients.cc) + countRow(fields.bcc, recipients.bcc)
}

export function hasNonTemplateRecipients(fields: Pick<EditorFields, 'to' | 'cc' | 'bcc'>, recipients: DraftTemplateRecipients = EMPTY_TEMPLATE_RECIPIENTS): boolean {
  const hasOther = (list: readonly Recipient[], owned: readonly string[]) =>
    list.some((item) => !item.valid || !owned.includes(item.address.trim().toLowerCase()))
  return hasOther(fields.to, recipients.to) || hasOther(fields.cc, recipients.cc) || hasOther(fields.bcc, recipients.bcc)
}

/**
 * No user-added recipients, and nothing written: empty, or (new mail only, as in the core) still exactly what the app
 * put there, such as an untouched template (including its preset recipients).
 */
export function fieldsAreBlank(fields: EditorFields, stamp: TemplateStamp, kind: DraftKind, templateFiles = 0) {
  if (fieldsAreEmpty(fields) && templateFiles === 0) return true
  if (kind !== 'new') return false
  const owned = templateRecipientsOf(stamp)
  if (hasNonTemplateRecipients(fields, owned)) return false
  return draftIsUntouched(fields.subject, fields.bodyHtml, stamp.fingerprint, templateFiles, countActiveTemplateRecipients(fields, owned))
}

/** Content identity for "changed since the window opened" (recipient chips compare by address). */
function contentKey(fields: EditorFields) {
  return JSON.stringify([
    fields.accountId, fields.senderAddress, toMailAddresses(fields.to), toMailAddresses(fields.cc), toMailAddresses(fields.bcc),
    fields.subject, fields.bodyHtml,
  ])
}

type Notice = { kind: 'conflict' } | { kind: 'conflictKept' } | { kind: 'locked' } | { kind: 'saved' }
type EditProtection = 'unverified' | 'conflict'

/**
 * Owns one draft's editable copy and keeps it saved (sending.md section 7).
 *
 * - Saves 1 s after typing stops; only one save is ever in flight, and edits made
 *   meanwhile go out in the next round, so a slow write never reorders anything.
 * - Every save names the revision this editor last saw. Conflicts normally reload
 *   the draft. Web keeps edits made during a conflicting save or attachment change
 *   on their original revision. On `draftLocked` the editor turns read-only.
 * - `flush` is for closing and sending: it writes what is pending and reports
 *   whether everything is saved.
 */
export function useDraftEditor(client: MailxClient, draftId: string, onNotice?: (notice: Notice) => void) {
  const [fields, setFields] = useState<EditorFields | null>(null)
  const [kind, setKind] = useState<DraftKind>('new')
  const [origin, setOrigin] = useState<DraftOrigin>('user')
  const [sourceEmailId, setSourceEmailId] = useState<string | null>(null)
  const [sourceSubject, setSourceSubject] = useState<string | null>(null)
  const [threadDetached, setThreadDetached] = useState(false)
  const sourceSubjectRef = useRef<string | null>(null)
  const threadDetachedRef = useRef(false)
  const pendingDetachThread = useRef<boolean | null>(null)
  const [problem, setProblem] = useState<EditorProblem | null>(null)
  const [status, setStatus] = useState<SaveStatus>('idle')
  const [queueLocked, setQueueLocked] = useState(false)
  const [discarding, setDiscarding] = useState(false)
  const [gone, setGone] = useState<'removed' | 'unsaved' | null>(null)
  // Attachments change through their own commands (each bumps the revision), so they stay out of `EditorFields`
  // and autosave: an add or remove must never overwrite text typed meanwhile.
  const [attachments, setAttachments] = useState<DraftAttachmentSummary[]>([])
  // Files the user added; files a template brought count only once the draft changes (see `fieldsAreBlank`).
  const attachmentCount = useRef(0)
  const templateFileCount = useRef(0)
  const [attaching, setAttaching] = useState(false)
  // Edits and reloads withdraw send and discard confirmations. A successful
  // autosave that only canonicalizes the HTML keeps both confirmations valid.
  const [changeToken, setChangeToken] = useState(0)
  const [templateStamp, setTemplateStamp] = useState<TemplateStamp>({ templateId: null, fingerprint: null, recipients: EMPTY_TEMPLATE_RECIPIENTS })
  const stamp = useRef<TemplateStamp>({ templateId: null, fingerprint: null, recipients: EMPTY_TEMPLATE_RECIPIENTS })
  const kindRef = useRef<DraftKind>('new')
  const applyStamp = useCallback((draft: Draft) => {
    const next: TemplateStamp = {
      templateId: draft.templateId,
      fingerprint: draft.untouchedFingerprint,
      recipients: draft.templateRecipients ?? EMPTY_TEMPLATE_RECIPIENTS,
    }
    stamp.current = next
    setTemplateStamp(next)
  }, [])

  const latest = useRef<EditorFields | null>(null)
  // The content as it was when the window opened; "不保存" on an existing draft restores it.
  const baseline = useRef<EditorFields | null>(null)
  const baselineThreadDetached = useRef<boolean | null>(null)
  const removed = useRef(false)
  const reloadAfterDiscard = useRef(false)
  // Removal is final, including while a load/save is still in flight.
  const detached = useRef<typeof gone>(null)
  const loadVersion = useRef(0)
  const lockVersion = useRef(0)
  const revision = useRef(0)
  const dirty = useRef(false)
  const saving = useRef<Promise<number | undefined> | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const alive = useRef(true)
  const failed = useRef(false)
  const editProtection = useRef<EditProtection | null>(null)
  const lockedRef = useRef(false)
  const attachmentsListRef = useRef<DraftAttachmentSummary[]>([])
  // An attachment command in flight; saves wait for it so two writers never name the same revision.
  const applyAttachments = useCallback((list: DraftAttachmentSummary[]) => {
    attachmentsListRef.current = list
    attachmentCount.current = list.filter((item) => !item.inline && !item.fromTemplate).length
    templateFileCount.current = list.filter((item) => !item.inline && item.fromTemplate).length
    setAttachments(list)
  }, [])
  const mutating = useRef<Promise<unknown> | null>(null)
  const untouched = useCallback(
    () => (latest.current
      ? draftIsUntouched(
        latest.current.subject,
        latest.current.bodyHtml,
        stamp.current.fingerprint,
        templateFileCount.current,
        countActiveTemplateRecipients(latest.current, templateRecipientsOf(stamp.current)),
      )
      : false),
    [],
  )
  const notice = useRef(onNotice)
  useEffect(() => { notice.current = onNotice })

  const protectEdits = useCallback((reason: EditProtection) => {
    const newlyConfirmed = reason === 'conflict' && editProtection.current !== 'conflict'
    editProtection.current = reason
    if (!dirty.current) return
    clearTimeout(timer.current)
    failed.current = true
    setStatus('failed')
    if (newlyConfirmed) notice.current?.({ kind: 'conflictKept' })
  }, [])

  const apply = useCallback((draft: Draft) => {
    const next = fieldsOf(draft)
    latest.current = next
    revision.current = draft.revision
    dirty.current = false
    failed.current = false
    editProtection.current = null
    setFields(next)
    applyAttachments(draft.attachments)
    applyStamp(draft)
    setChangeToken((value) => value + 1)
    kindRef.current = draft.kind
    setKind(draft.kind)
    setOrigin(draft.origin)
    setSourceEmailId(draft.sourceEmailId)
    const nextSourceSubject = draft.sourceSubject ?? null
    const nextThreadDetached = Boolean(draft.threadDetached)
    sourceSubjectRef.current = nextSourceSubject
    threadDetachedRef.current = nextThreadDetached
    pendingDetachThread.current = null
    setSourceSubject(nextSourceSubject)
    setThreadDetached(nextThreadDetached)
    setStatus('idle')
  }, [applyAttachments, applyStamp])

  // Queue events can release the queue lock while a confirmed Web discard is still pending.
  const isLocked = useCallback(() => lockedRef.current || (transport === 'http' && removed.current), [])

  // A Web command may answer after a newer queue event or reconnect snapshot.
  const setLocked = useCallback((locked: boolean, expectedVersion = lockVersion.current) => {
    if (transport === 'http' && expectedVersion !== lockVersion.current) return false
    lockVersion.current += 1
    lockedRef.current = locked
    setQueueLocked(locked)
    if (transport === 'http' && locked && dirty.current) {
      clearTimeout(timer.current)
      failed.current = true
      setStatus('failed')
    }
    return true
  }, [])

  const markGone = useCallback((keepInput = false) => {
    detached.current = keepInput && transport === 'http' ? 'unsaved' : 'removed'
    clearTimeout(timer.current)
    dirty.current = false
    failed.current = false
    pendingDetachThread.current = null
    setStatus('idle')
    setGone(detached.current)
  }, [])

  const reload = useCallback((mode: 'foreground' | 'background' | 'saveConflict' = 'foreground'): Promise<boolean> => {
    const background = mode === 'background'
    const pending = () => dirty.current || failed.current || saving.current || mutating.current || removed.current
    if (detached.current || !alive.current || (background && pending())) return Promise.resolve(false)
    if (!background) clearTimeout(timer.current)
    const ticket = ++loadVersion.current
    const before = latest.current
    const seen = revision.current
    const stale = () => !alive.current || detached.current || ticket !== loadVersion.current
      || (transport === 'http' && latest.current !== before)
      || (mode === 'saveConflict' && (removed.current || revision.current !== seen))
      || (background && (pending() || revision.current !== seen))
    return client.getDraft(draftId).then((draft) => {
      if (stale()) return false
      baseline.current ??= fieldsOf(draft)
      baselineThreadDetached.current ??= Boolean(draft.threadDetached)
      if (!background || !before || draft.revision !== seen) {
        const recovered = background && editProtection.current === 'unverified'
        apply(draft)
        if (recovered) notice.current?.({ kind: 'saved' })
      }
      setProblem(null)
      return true
    }, (cause) => {
      if (stale()) return false
      // A failed conflict read must leave the submitted text available to copy.
      if (clientFailureCode(cause) === 'notFound') markGone(mode === 'saveConflict')
      else if (mode === 'foreground' || !before) setProblem(clientFailure(cause))
      return false
    })
  }, [apply, client, draftId, markGone])

  useEffect(() => {
    alive.current = true
    void reload()
    return () => {
      alive.current = false
      loadVersion.current += 1
      lockVersion.current += 1
      clearTimeout(timer.current)
    }
  }, [reload])

  useEffect(() => client.onAccountRemoved((report) => {
    // The draft may have changed sender since this window opened. Only the
    // committed deletion report can tell us whether this draft was removed.
    if (!report.draftIds.includes(draftId)) return
    markGone()
  }), [client, draftId, markGone])

  // Draft details have no lock bit. A blank draft can also be absent from
  // the list, so only a live queue entry establishes a lock after a gap.
  useEffect(() => client.onResync(() => {
    if (!alive.current || detached.current) return
    // During discard only the content needs to wait. Queue state can already supersede the delete response.
    if (removed.current) reloadAfterDiscard.current = true
    else void reload('background')
    const ticket = ++lockVersion.current
    void client.listOutbox().then((items) => {
      if (!alive.current || detached.current || ticket !== lockVersion.current) return
      setLocked(items.some((item) => item.draftId === draftId && (
        item.state === 'queued' || item.state === 'sending' || (item.state === 'unknown' && !item.resolution)
      )))
    }, () => undefined)
  }), [client, draftId, reload, setLocked])

  // The queue holds, releases or deletes this draft: follow it.
  useEffect(() => client.onDrafts((change) => {
    if (change.draftId !== draftId || detached.current) return
    if (change.change === 'locked') setLocked(true)
    else if (change.change === 'unlocked') {
      setLocked(false)
      void reload(transport === 'http' ? 'background' : 'foreground')
    } else if (change.change === 'deleted' && !removed.current) {
      markGone(dirty.current || failed.current || Boolean(saving.current))
    }
  }), [client, draftId, markGone, reload, setLocked])

  const runSave = useCallback((): Promise<number | undefined> => {
    if (detached.current || !alive.current) return Promise.resolve(undefined)
    if (saving.current) return saving.current
    let running = true
    const round = (async () => {
      let acknowledged: number | undefined
      try {
        if (mutating.current) {
          await mutating.current.catch(() => undefined)
          // A slow attachment read can outlast the autosave timer.
          if (editProtection.current && failed.current) return
        }
        while (dirty.current && alive.current && !detached.current && !lockedRef.current) {
          const snapshot = latest.current
          if (!snapshot) return
          const lockAtSave = lockVersion.current
          const detachThread = pendingDetachThread.current
          pendingDetachThread.current = null
          dirty.current = false
          // Local saves are usually instant: only a slow one earns a "saving" label.
          const slow = setTimeout(() => { if (alive.current && !detached.current) setStatus('saving') }, SAVING_INDICATOR_DELAY_MS)
          try {
            const saved = await client.updateDraft({
              id: draftId,
              expectedRevision: revision.current,
              accountId: snapshot.accountId,
              senderAddress: snapshot.senderAddress,
              to: toMailAddresses(snapshot.to),
              cc: toMailAddresses(snapshot.cc),
              bcc: toMailAddresses(snapshot.bcc),
              subject: snapshot.subject,
              bodyHtml: snapshot.bodyHtml,
              ...(detachThread !== null ? { detachThread } : {}),
            })
            clearTimeout(slow)
            if (!alive.current || detached.current) return
            revision.current = saved.revision
            acknowledged = saved.revision
            failed.current = false
            editProtection.current = null
            const savedDetached = Boolean(saved.threadDetached)
            if (pendingDetachThread.current === null) {
              threadDetachedRef.current = savedDetached
              setThreadDetached(savedDetached)
            }
            if (saved.sourceSubject !== undefined) {
              const nextSourceSubject = saved.sourceSubject ?? null
              sourceSubjectRef.current = nextSourceSubject
              setSourceSubject(nextSourceSubject)
            }
            // The core may have filled variables and moved the "nothing written yet" mark along.
            applyStamp(saved)
            if (alive.current && !dirty.current) {
              // Only accept canonical content when no newer typing would be replaced.
              if (saved.bodyHtml !== snapshot.bodyHtml) {
                const canonical = { ...snapshot, bodyHtml: saved.bodyHtml }
                latest.current = canonical
                setFields(canonical)
              }
              const empty = saved.to.length + saved.cc.length + saved.bcc.length === 0 && !saved.subject.trim() && !saved.bodyText.trim()
              setStatus(empty || fieldsAreBlank(latest.current ?? snapshot, stamp.current, kindRef.current, templateFileCount.current) ? 'idle' : 'saved')
              if (transport === 'http') notice.current?.({ kind: 'saved' })
            }
          } catch (cause) {
            clearTimeout(slow)
            if (!alive.current || detached.current) return
            const code = clientFailureCode(cause)
            if (code === 'conflict' && transport !== 'http') {
              dirty.current = false
              notice.current?.({ kind: 'conflict' })
              await reload()
              return
            }
            if (code === 'conflict' && !dirty.current && !editProtection.current) {
              const loaded = await reload('saveConflict')
              if (!alive.current || detached.current) return
              if (loaded && !dirty.current) {
                notice.current?.({ kind: 'conflict' })
                return
              }
            }
            if (code === 'notFound') {
              markGone(true)
              return
            }
            if (detachThread !== null && pendingDetachThread.current === null) {
              pendingDetachThread.current = detachThread
            }
            if (code === 'conflict') {
              dirty.current = true
              protectEdits('conflict')
              return
            }
            if (transport === 'http' && code === 'transport') {
              // The write may have committed. Keep the original revision and
              // run the next edit if its timer fired or a flush is waiting.
              editProtection.current = 'unverified'
              if (dirty.current && timer.current === undefined && !lockedRef.current) continue
            }
            const retryable = code !== 'draftLocked' || transport === 'http'
            dirty.current = retryable
            failed.current = retryable
            setStatus(retryable ? 'failed' : 'idle')
            if (code === 'draftLocked' && setLocked(true, lockAtSave)) {
              notice.current?.({ kind: 'locked' })
            }
            return
          }
        }
        return acknowledged
      } finally {
        running = false
        saving.current = null
      }
    })()
    // With nothing to write the round is over before it gets here; keeping it would block every later save
    // and leave `flush` awaiting a settled promise forever, which freezes the window.
    if (running) saving.current = round
    return round
  }, [applyStamp, client, draftId, markGone, protectEdits, reload, setLocked])

  const update = useCallback((patch: Partial<EditorFields>) => {
    if (detached.current || !alive.current || isLocked() || !latest.current) return
    const next = { ...latest.current, ...patch }
    latest.current = next
    if (
      patch.subject !== undefined
      && threadDetachedRef.current
      && sourceSubjectRef.current !== null
      && normalizeThreadSubject(next.subject) === normalizeThreadSubject(sourceSubjectRef.current)
    ) {
      // Editing the subject back to match the original topic automatically re-attaches the reply.
      threadDetachedRef.current = false
      pendingDetachThread.current = false
      setThreadDetached(false)
    }
    if (transport === 'http') loadVersion.current += 1
    dirty.current = true
    setFields(next)
    setChangeToken((value) => value + 1)
    // Only a confirmed reload can resolve a known revision conflict.
    if (editProtection.current === 'conflict') return protectEdits('conflict')
    failed.current = false
    // A blank draft is not kept, so don't leave "已保存" up while it waits to save.
    if (fieldsAreBlank(next, stamp.current, kindRef.current, templateFileCount.current)) setStatus('idle')
    clearTimeout(timer.current)
    timer.current = setTimeout(() => {
      timer.current = undefined
      void runSave()
    }, AUTOSAVE_DELAY_MS)
  }, [isLocked, protectEdits, runSave])

  const setReplyThreadDetached = useCallback((nextDetached: boolean) => {
    if (detached.current || !alive.current || isLocked() || !latest.current) return
    if (kindRef.current !== 'reply' && kindRef.current !== 'replyAll') return
    if (threadDetachedRef.current === nextDetached) return
    threadDetachedRef.current = nextDetached
    pendingDetachThread.current = nextDetached
    setThreadDetached(nextDetached)
    if (transport === 'http') loadVersion.current += 1
    dirty.current = true
    setChangeToken((value) => value + 1)
    if (editProtection.current === 'conflict') return protectEdits('conflict')
    failed.current = false
    clearTimeout(timer.current)
    timer.current = undefined
    void runSave()
  }, [isLocked, protectEdits, runSave])

  /** Writes what is pending. `ok` means nothing unsaved remains. */
  const flush = useCallback(async (maxMs = FLUSH_LIMIT_MS): Promise<{ ok: boolean }> => {
    clearTimeout(timer.current)
    timer.current = undefined
    if (detached.current || !alive.current || editProtection.current === 'conflict') return { ok: false }
    if (lockedRef.current) return { ok: !dirty.current && !saving.current && !failed.current }
    let limit: ReturnType<typeof setTimeout> | undefined
    const timeout = new Promise<void>((resolve) => { limit = setTimeout(resolve, maxMs) })
    try {
      await Promise.race([(async () => {
        // A save already running may finish before the newest edits go out. Once the queue holds the draft
        // nothing more can be written, so what is left stays unsaved instead of being retried forever.
        while (!detached.current && alive.current && (saving.current || (dirty.current && !lockedRef.current))) {
          if (saving.current) await saving.current
          else {
            await runSave()
            if (failed.current) return
          }
          if (failed.current) return
        }
      })(), timeout])
    } finally {
      clearTimeout(limit)
    }
    return { ok: !detached.current && alive.current && !dirty.current && !saving.current && !failed.current }
  }, [runSave])

  const handleMutationConflict = useCallback(async () => {
    if (transport !== 'http' || !dirty.current) await reload()
    if (transport === 'http' && alive.current && !detached.current && dirty.current) protectEdits('conflict')
  }, [protectEdits, reload])

  /**
   * Flushes pending text before changing attachments. Web checks the returned fields against
   * that snapshot before advancing the revision, including after a partially committed batch.
   */
  const mutateAttachments = useCallback(async (command: (expectedRevision: number) => Promise<Draft | null | { draft: Draft; inserted: InlineImage[] }>): Promise<InlineImage[]> => {
    if (detached.current || !alive.current || isLocked() || mutating.current) return []
    setAttaching(true)
    const run = (async (): Promise<InlineImage[]> => {
      const { ok } = await flush()
      if (!ok) throw new DraftUnsavedError()
      const submitted = latest.current
      const previousIds = new Set(attachmentsListRef.current.map((item) => item.id))
      const lockAtSave = lockVersion.current
      const acceptAttachments = (draft: Draft) => {
        // Local typing can use the new revision only if the saved fields still match.
        if (transport === 'http' && submitted && contentKey(fieldsOf(draft)) !== contentKey(submitted)) {
          if (dirty.current) protectEdits('conflict')
          else apply(draft)
          return false
        }
        editProtection.current = null
        revision.current = draft.revision
        applyAttachments(draft.attachments)
        return true
      }
      try {
        const result = await command(revision.current)
        if (!result || !alive.current || detached.current) return []
        const draft = 'draft' in result ? result.draft : result
        if (!acceptAttachments(draft)) return []
        if (kindRef.current === 'new' && !lockedRef.current && latest.current !== null && latest.current.subject.trim() === '') {
          const addedRegular = draft.attachments.find(
            (item) => !previousIds.has(item.id) && !item.inline && !item.fromTemplate,
          )
          const suggested = addedRegular ? subjectFromAttachmentName(addedRegular.fileName) : ''
          if (suggested) update({ subject: suggested })
        }
        return 'draft' in result ? result.inserted : []
      } catch (cause) {
        if (!alive.current || detached.current) throw cause
        const code = clientFailureCode(cause)
        if (code === 'conflict') {
          await handleMutationConflict()
        } else if (code === 'draftLocked') setLocked(true, lockAtSave)
        else {
          try {
            const current = await client.getDraft(draftId)
            if (alive.current && !detached.current) acceptAttachments(current)
          } catch {
            // A lost response can hide a committed change. Keep the original revision
            // and protect local input until a read or a successful save confirms it.
            if (transport === 'http' && alive.current && !detached.current) protectEdits('unverified')
          }
        }
        throw cause
      }
    })()
    mutating.current = run
    try {
      return await run
    } finally {
      mutating.current = null
      if (alive.current) setAttaching(false)
    }
  }, [apply, applyAttachments, client, draftId, flush, handleMutationConflict, isLocked, protectEdits, setLocked, update])

  /** Opens the host's file picker and attaches the choice. */
  const addAttachments = useCallback(
    () => mutateAttachments((expectedRevision) => client.addAttachments(draftId, expectedRevision)),
    [client, draftId, mutateAttachments],
  )
  /**
   * Adds the files of an OS drop, as attachments or as body images. Resolves with the images to insert and how many
   * images the body refused and were attached instead.
   */
  const addDroppedAttachments = useCallback(async (dropId: string, placement: 'attachment' | 'inline') => {
    let attachedInstead = 0
    const inserted = await mutateAttachments(async (expectedRevision) => {
      const result = await client.addDroppedAttachments({ draftId, expectedRevision, dropId, placement })
      attachedInstead = result?.attachedInstead ?? 0
      return result
    })
    return { inserted, attachedInstead }
  }, [client, draftId, mutateAttachments])
  /** Reads copied local files from the OS clipboard; images come back for the body, other files are attached. */
  const addClipboardAttachments = useCallback(async (): Promise<{ matched: boolean; inserted: InlineImage[]; folders: number }> => {
    let matched = false
    let folders = 0
    const inserted = await mutateAttachments(async (expectedRevision) => {
      const result = await client.addClipboardAttachments(draftId, expectedRevision)
      matched = result !== null
      folders = result?.folders ?? 0
      return result?.draft ? { draft: result.draft, inserted: result.inserted } : null
    })
    return { matched, inserted, folders }
  }, [client, draftId, mutateAttachments])
  /** Attaches one pasted file from its bytes. */
  const addAttachmentFile = useCallback(
    (file: File) =>
      file.arrayBuffer().then((bytes) =>
        mutateAttachments((expectedRevision) =>
          client.addAttachmentBytes(draftId, expectedRevision, file.name || 'attachment', new Uint8Array(bytes)),
        ),
      ),
    [client, draftId, mutateAttachments],
  )
  /** Opens the host's image picker; resolves with the images added (empty when cancelled). */
  const addInlineImages = useCallback(
    () => mutateAttachments((expectedRevision) => client.addInlineImages(draftId, expectedRevision)),
    [client, draftId, mutateAttachments],
  )
  /** Adds one pasted or dropped image. The body is flushed first, so earlier images stay referenced. */
  const addInlineImageBytes = useCallback(
    (file: File) => file.arrayBuffer().then((bytes) => mutateAttachments((expectedRevision) => client.addInlineImageBytes(draftId, expectedRevision, file.name, new Uint8Array(bytes)))),
    [client, draftId, mutateAttachments],
  )
  const removeAttachment = useCallback(
    (attachmentId: string) => mutateAttachments((expectedRevision) => client.removeAttachment({ draftId, attachmentId, expectedRevision })),
    [client, draftId, mutateAttachments],
  )

  /**
   * Runs one command that rewrites the saved body (a signature or template switch) after flushing pending edits,
   * then takes the body, subject, attachments and template stamp from the answer.
   */
  const rewriteBody = useCallback(async (
    operation: 'signature' | 'template',
    command: (expectedRevision: number) => Promise<Draft>,
    { onlyIfUntouched = false }: { onlyIfUntouched?: boolean } = {},
  ): Promise<Draft | null> => {
    if (detached.current || !alive.current || isLocked() || mutating.current) return null
    // The automatic template was selected for the sender before the flush.
    const sender = onlyIfUntouched && transport === 'http' ? latest.current : null
    const senderChanged = () => sender && (sender.accountId !== latest.current?.accountId || sender.senderAddress !== latest.current?.senderAddress)
    setAttaching(true)
    const run = (async (): Promise<Draft | null> => {
      const beforeFlush = loadVersion.current
      const { ok } = await flush()
      if (!ok) throw new DraftUnsavedError()
      // The user agreed to replace only the content present when they chose the template.
      if (transport === 'http' && operation === 'template' && !onlyIfUntouched && loadVersion.current !== beforeFlush) return null
      if (onlyIfUntouched && (senderChanged() || !untouched())) return null
      const lockAtSave = lockVersion.current
      try {
        const savedHtml = dirty.current ? undefined : latest.current?.bodyHtml
        const before = latest.current
        const draft = await command(revision.current)
        if (!alive.current || detached.current) return null
        // A text save cannot undo another sender's template attachments.
        if (senderChanged() && (templateFileCount.current > 0 || draft.attachments.some((file) => file.fromTemplate))) {
          protectEdits('conflict')
          return null
        }
        revision.current = draft.revision
        editProtection.current = null
        applyAttachments(draft.attachments)
        applyStamp(draft)
        // Never import another sender's preset recipients into the current draft.
        if (onlyIfUntouched && latest.current !== before && (transport !== 'http' || senderChanged())) return draft
        const current = latest.current ?? fieldsOf(draft)
        const next = operation === 'signature'
          ? { ...current, bodyHtml: current.bodyHtml === savedHtml ? draft.bodyHtml : mergeDraftSignature(current.bodyHtml, draft.bodyHtml, draft.kind) }
          : applyTemplateFields(draft, before, current)
        latest.current = next
        setFields(next)
        setChangeToken((value) => value + 1)
        return draft
      } catch (cause) {
        if (!alive.current || detached.current) throw cause
        const code = clientFailureCode(cause)
        if (code === 'conflict') await handleMutationConflict()
        else if (transport === 'http' && code === 'transport') editProtection.current = 'unverified'
        else if (code === 'draftLocked') setLocked(true, lockAtSave)
        throw cause
      }
    })()
    mutating.current = run
    try {
      return await run
    } finally {
      mutating.current = null
      if (alive.current) setAttaching(false)
    }
  }, [applyAttachments, applyStamp, flush, handleMutationConflict, isLocked, protectEdits, setLocked, untouched])

  /** Replaces or removes the draft's signature block after flushing pending edits. */
  const applySignature = useCallback(
    (signatureId: string | null) => rewriteBody('signature', (expectedRevision) => client.applyDraftSignature({ draftId, expectedRevision, signatureId })),
    [client, draftId, rewriteBody],
  )

  /** Replaces what the user wrote with a template (`null` clears it); new mail may take the template's subject. */
  const applyTemplate = useCallback(
    (templateId: string | null) => rewriteBody('template', (expectedRevision) => client.applyDraftTemplate({ draftId, expectedRevision, templateId })),
    [client, draftId, rewriteBody],
  )

  /**
   * Applies a template on the app's own initiative (sending.md section 17.10): only while nothing is written, checked
   * again once pending edits are saved. `busy` means another body or attachment command is running; try again after `idle`.
   */
  const followTemplate = useCallback(async (templateId: string | null): Promise<'applied' | 'skipped' | 'busy'> => {
    if (mutating.current) return 'busy'
    const draft = await rewriteBody('template', (expectedRevision) => client.applyDraftTemplate({ draftId, expectedRevision, templateId }), { onlyIfUntouched: true })
    return draft ? 'applied' : 'skipped'
  }, [client, draftId, rewriteBody])

  /** Resolves once no body or attachment command is running. */
  const idle = useCallback(async () => {
    while (mutating.current) await mutating.current.catch(() => undefined)
  }, [])

  /** Retries a failed save now. */
  const retry = useCallback(() => {
    if (detached.current || !alive.current || !dirty.current) return
    failed.current = false
    void runSave()
  }, [runSave])

  const remove = useCallback(async () => {
    if (detached.current || !alive.current) return
    clearTimeout(timer.current)
    const wasDirty = dirty.current
    dirty.current = false
    removed.current = true
    if (transport === 'http') setDiscarding(true)
    reloadAfterDiscard.current = false
    // Only a successful save by this editor can advance a pending discard.
    // A reload after conflict may have picked up another tab's revision.
    const visibleRevision = revision.current || 1
    const savedRevision = saving.current ? await saving.current : undefined
    if (detached.current || !alive.current) return
    const lockAtSave = lockVersion.current
    try {
      if (transport === 'http') await client.deleteDraft(draftId, savedRevision ?? visibleRevision)
      else await client.deleteDraft(draftId)
    } catch (cause) {
      if (detached.current || !alive.current) return
      const code = clientFailureCode(cause)
      if (transport === 'http' && code === 'notFound') return
      removed.current = false
      if (transport === 'http') {
        setDiscarding(false)
        if (code === 'conflict' && !dirty.current) {
          // The failed confirmation covers only the revision seen before the
          // delete. Show the other tab's draft for a new decision.
          await reload()
        } else {
          if (wasDirty) {
            dirty.current = true
            failed.current = true
            setStatus('failed')
          }
          if (code === 'draftLocked') setLocked(true, lockAtSave)
          if (reloadAfterDiscard.current) void reload('background')
        }
      }
      throw cause
    }
  }, [client, draftId, reload, setLocked])

  /** Whether the content differs from what the window opened with. */
  const changed = useCallback(() => {
    const now = latest.current
    const before = baseline.current
    if (!now || !before) return false
    return contentKey(now) !== contentKey(before)
      || (baselineThreadDetached.current !== null && threadDetachedRef.current !== baselineThreadDetached.current)
  }, [])

  /** Writes the opening content back (after any save in flight), at the latest revision. */
  const restoreBaseline = useCallback(async () => {
    if (detached.current || !alive.current) return
    clearTimeout(timer.current)
    pendingDetachThread.current = null
    dirty.current = false
    if (saving.current) await saving.current
    if (detached.current || !alive.current) return
    const before = baseline.current
    if (!before || lockedRef.current || !changed()) return
    const isReplyDraft = kindRef.current === 'reply' || kindRef.current === 'replyAll'
    const saved = await client.updateDraft({
      id: draftId,
      expectedRevision: revision.current,
      accountId: before.accountId,
      senderAddress: before.senderAddress,
      to: toMailAddresses(before.to),
      cc: toMailAddresses(before.cc),
      bcc: toMailAddresses(before.bcc),
      subject: before.subject,
      bodyHtml: before.bodyHtml,
      ...(isReplyDraft && baselineThreadDetached.current !== null ? { detachThread: baselineThreadDetached.current } : {}),
    })
    if (detached.current || !alive.current) return
    revision.current = saved.revision
  }, [changed, client, draftId])

  return {
    fields,
    kind,
    origin,
    sourceEmailId,
    sourceSubject,
    threadDetached,
    setReplyThreadDetached,
    problem,
    status,
    readOnly: queueLocked || discarding || gone === 'unsaved',
    queueLocked,
    gone: gone !== null,
    showRemovedInput: gone === 'unsaved',
    attachments,
    attaching,
    addAttachments,
    addDroppedAttachments,
    addClipboardAttachments,
    addAttachmentFile,
    addInlineImages,
    addInlineImageBytes,
    removeAttachment,
    applySignature,
    applyTemplate,
    templateStamp,
    followTemplate,
    idle,
    /** Whether the draft still holds only what the app made, so a template switch needs no confirmation. */
    isUntouched: untouched,
    changeToken,
    update,
    flush,
    retry,
    hasSaveConflict: () => editProtection.current === 'conflict',
    invalidatePendingRead: () => { loadVersion.current += 1 },
    reload,
    remove,
    changed,
    hasUnsavedChanges: () => !detached.current && (dirty.current || Boolean(saving.current) || failed.current),
    hasRemovedInput: () => detached.current === 'unsaved',
    restoreBaseline,
    lockVersion: () => lockVersion.current,
    markLocked: (version: number) => setLocked(true, version),
    isLocked,
    revision: () => revision.current,
    isEmpty: () => (latest.current ? fieldsAreBlank(latest.current, stamp.current, kindRef.current, templateFileCount.current) && attachmentCount.current === 0 : false),
    latest: () => latest.current,
    isAvailable: () => alive.current && !detached.current,
  }
}

/** Attachments were not changed because pending text could not be written first. */
export class DraftUnsavedError extends Error {}

export type DraftEditor = ReturnType<typeof useDraftEditor>
