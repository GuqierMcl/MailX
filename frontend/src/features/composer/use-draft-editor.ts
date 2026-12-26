import { useCallback, useEffect, useRef, useState } from 'react'
import type { Draft, DraftAttachmentSummary, DraftKind, DraftOrigin, DraftTemplateRecipients, InlineImage } from '@/generated/accounts'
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

type Notice = { kind: 'conflict' } | { kind: 'locked' }

/**
 * Owns one draft's editable copy and keeps it saved (sending.md section 7).
 *
 * - Saves 1 s after typing stops; only one save is ever in flight, and edits made
 *   meanwhile go out in the next round, so a slow write never reorders anything.
 * - Every save names the revision this editor last saw. On `conflict` the draft is
 *   reloaded from the core and the local edits are dropped (never merged silently);
 *   on `draftLocked` the editor turns read-only.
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
  const [readOnly, setReadOnly] = useState(false)
  const [gone, setGone] = useState(false)
  // Attachments change through their own commands (each bumps the revision), so they stay out of `EditorFields`
  // and autosave: an add or remove must never overwrite text typed meanwhile.
  const [attachments, setAttachments] = useState<DraftAttachmentSummary[]>([])
  // Files the user added; files a template brought count only once the draft changes (see `fieldsAreBlank`).
  const attachmentCount = useRef(0)
  const templateFileCount = useRef(0)
  const [attaching, setAttaching] = useState(false)
  // User edits and reloads withdraw send confirmation; an acknowledgement that
  // merely canonicalizes HTML must not invalidate the save it just confirmed.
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
  // Account removal is final, including while a load/save is still in flight.
  const detached = useRef(false)
  const revision = useRef(0)
  const dirty = useRef(false)
  const saving = useRef<Promise<void> | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const alive = useRef(true)
  const failed = useRef(false)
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

  const apply = useCallback((draft: Draft) => {
    const next = fieldsOf(draft)
    latest.current = next
    revision.current = draft.revision
    dirty.current = false
    failed.current = false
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

  const setLocked = useCallback((locked: boolean) => {
    lockedRef.current = locked
    setReadOnly(locked)
  }, [])

  const reload = useCallback(async () => {
    clearTimeout(timer.current)
    if (detached.current || !alive.current) return
    try {
      const draft = await client.getDraft(draftId)
      if (!alive.current || detached.current) return
      apply(draft)
      setProblem(null)
    } catch (cause) {
      if (!alive.current || detached.current) return
      if (clientFailureCode(cause) === 'notFound') setGone(true)
      else setProblem(clientFailure(cause))
    }
  }, [apply, client, draftId])

  useEffect(() => {
    alive.current = true
    // The first load, written as a promise chain rather than `reload()` so no state is set inside the effect body.
    client.getDraft(draftId).then(
      (draft) => {
        if (!alive.current || detached.current) return
        baseline.current ??= fieldsOf(draft)
        baselineThreadDetached.current ??= Boolean(draft.threadDetached)
        apply(draft)
        setProblem(null)
      },
      (cause) => {
        if (!alive.current || detached.current) return
        if (clientFailureCode(cause) === 'notFound') setGone(true)
        else setProblem(clientFailure(cause))
      },
    )
    return () => {
      alive.current = false
      clearTimeout(timer.current)
    }
  }, [apply, client, draftId])

  useEffect(() => client.onAccountRemoved((report) => {
    // The draft may have changed sender since this window opened. Only the
    // committed deletion report can tell us whether this draft was removed.
    if (!report.draftIds.includes(draftId)) return
    detached.current = true
    clearTimeout(timer.current)
    dirty.current = false
    failed.current = false
    setGone(true)
  }), [client, draftId])

  // The queue holds, releases or deletes this draft: follow it.
  useEffect(() => client.onDrafts((change) => {
    if (change.draftId !== draftId || detached.current) return
    if (change.change === 'locked') setLocked(true)
    else if (change.change === 'unlocked') {
      setLocked(false)
      void reload()
    } else if (change.change === 'deleted' && !removed.current) setGone(true)
  }), [client, draftId, reload, setLocked])

  const runSave = useCallback((): Promise<void> => {
    if (detached.current || !alive.current) return Promise.resolve()
    if (saving.current) return saving.current
    let running = true
    const round = (async () => {
      try {
        if (mutating.current) await mutating.current.catch(() => undefined)
        while (dirty.current && alive.current && !detached.current && !lockedRef.current) {
          const snapshot = latest.current
          if (!snapshot) return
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
            failed.current = false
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
            }
          } catch (cause) {
            clearTimeout(slow)
            if (!alive.current || detached.current) return
            const code = clientFailureCode(cause)
            if (code === 'conflict') {
              // Someone else saved a newer version: show it rather than overwrite it.
              dirty.current = false
              notice.current?.({ kind: 'conflict' })
              await reload()
              return
            }
            if (code === 'draftLocked') {
              dirty.current = false
              setLocked(true)
              setStatus('idle')
              notice.current?.({ kind: 'locked' })
              return
            }
            if (code === 'notFound') setGone(true)
            if (detachThread !== null && pendingDetachThread.current === null) {
              pendingDetachThread.current = detachThread
            }
            dirty.current = true
            failed.current = true
            if (alive.current) setStatus('failed')
            return
          }
        }
      } finally {
        running = false
        saving.current = null
      }
    })()
    // With nothing to write the round is over before it gets here; keeping it would block every later save
    // and leave `flush` awaiting a settled promise forever, which freezes the window.
    if (running) saving.current = round
    return round
  }, [applyStamp, client, draftId, reload, setLocked])

  const update = useCallback((patch: Partial<EditorFields>) => {
    if (detached.current || !alive.current || lockedRef.current || !latest.current) return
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
    dirty.current = true
    failed.current = false
    setFields(next)
    setChangeToken((value) => value + 1)
    // A blank draft is not kept, so don't leave "已保存" up while it waits to save.
    if (fieldsAreBlank(next, stamp.current, kindRef.current, templateFileCount.current)) setStatus('idle')
    clearTimeout(timer.current)
    timer.current = setTimeout(() => { void runSave() }, AUTOSAVE_DELAY_MS)
  }, [runSave])

  const setReplyThreadDetached = useCallback((nextDetached: boolean) => {
    if (detached.current || !alive.current || lockedRef.current || !latest.current) return
    if (kindRef.current !== 'reply' && kindRef.current !== 'replyAll') return
    if (threadDetachedRef.current === nextDetached) return
    threadDetachedRef.current = nextDetached
    pendingDetachThread.current = nextDetached
    setThreadDetached(nextDetached)
    dirty.current = true
    failed.current = false
    setChangeToken((value) => value + 1)
    clearTimeout(timer.current)
    void runSave()
  }, [runSave])

  /** Writes what is pending. `ok` means nothing unsaved remains. */
  const flush = useCallback(async (maxMs = FLUSH_LIMIT_MS): Promise<{ ok: boolean }> => {
    clearTimeout(timer.current)
    if (detached.current || !alive.current) return { ok: false }
    if (lockedRef.current) return { ok: true }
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

  /**
   * Runs one attachment command against the saved revision. Pending text is written first, and only the
   * revision and the attachment list are taken from the answer, never the text, so typing is not clobbered.
   * A failure rethrows after resyncing (earlier files of a multi-file add may have gone through).
   */
  const mutateAttachments = useCallback(async (command: (expectedRevision: number) => Promise<Draft | null | { draft: Draft; inserted: InlineImage[] }>): Promise<InlineImage[]> => {
    if (detached.current || !alive.current || lockedRef.current || mutating.current) return []
    setAttaching(true)
    const run = (async (): Promise<InlineImage[]> => {
      const { ok } = await flush()
      if (!ok) throw new DraftUnsavedError()
      const previousIds = new Set(attachmentsListRef.current.map((item) => item.id))
      try {
        const result = await command(revision.current)
        if (!result || !alive.current || detached.current) return []
        const draft = 'draft' in result ? result.draft : result
        revision.current = draft.revision
        applyAttachments(draft.attachments)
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
        if (code === 'conflict') await reload()
        else if (code === 'draftLocked') setLocked(true)
        else {
          try {
            const current = await client.getDraft(draftId)
            if (alive.current && !detached.current) {
              revision.current = current.revision
              applyAttachments(current.attachments)
            }
          } catch { /* the original failure is the one to show */ }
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
  }, [applyAttachments, client, draftId, flush, reload, setLocked, update])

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
    if (detached.current || !alive.current || lockedRef.current || mutating.current) return null
    setAttaching(true)
    const run = (async (): Promise<Draft | null> => {
      const { ok } = await flush()
      if (!ok) throw new DraftUnsavedError()
      if (onlyIfUntouched && !untouched()) return null
      try {
        const savedHtml = dirty.current ? undefined : latest.current?.bodyHtml
        const before = latest.current
        const draft = await command(revision.current)
        if (!alive.current || detached.current) return null
        revision.current = draft.revision
        applyAttachments(draft.attachments)
        applyStamp(draft)
        // Typed while an automatic switch was on its way: what was typed wins and goes out with the next save.
        if (onlyIfUntouched && latest.current !== before) return draft
        const current = latest.current ?? fieldsOf(draft)
        const next = operation === 'signature'
          ? { ...current, bodyHtml: current.bodyHtml === savedHtml ? draft.bodyHtml : mergeDraftSignature(current.bodyHtml, draft.bodyHtml, draft.kind) }
          : {
            ...current,
            to: recipientsFromAddresses(draft.to),
            cc: recipientsFromAddresses(draft.cc),
            bcc: recipientsFromAddresses(draft.bcc),
            subject: draft.subject,
            bodyHtml: draft.bodyHtml,
          }
        latest.current = next
        setFields(next)
        setChangeToken((value) => value + 1)
        return draft
      } catch (cause) {
        if (!alive.current || detached.current) throw cause
        const code = clientFailureCode(cause)
        if (code === 'conflict') await reload()
        else if (code === 'draftLocked') setLocked(true)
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
  }, [applyAttachments, applyStamp, flush, reload, setLocked, untouched])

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
    dirty.current = false
    removed.current = true
    if (saving.current) await saving.current
    if (detached.current || !alive.current) return
    try {
      await client.deleteDraft(draftId)
    } catch (cause) {
      if (detached.current || !alive.current) return
      removed.current = false
      throw cause
    }
  }, [client, draftId])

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
    readOnly,
    gone,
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
    reload,
    remove,
    changed,
    hasUnsavedChanges: () => dirty.current || Boolean(saving.current) || failed.current,
    restoreBaseline,
    markLocked: () => setLocked(true),
    isLocked: () => lockedRef.current,
    revision: () => revision.current,
    isEmpty: () => (latest.current ? fieldsAreBlank(latest.current, stamp.current, kindRef.current, templateFileCount.current) && attachmentCount.current === 0 : false),
    latest: () => latest.current,
    isAvailable: () => alive.current && !detached.current,
  }
}

/** Attachments were not changed because pending text could not be written first. */
export class DraftUnsavedError extends Error {}

export type DraftEditor = ReturnType<typeof useDraftEditor>
