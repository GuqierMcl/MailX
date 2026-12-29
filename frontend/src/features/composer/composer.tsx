import { errorText } from '@/i18n/errors'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref } from 'react'
import { DragDropProvider, DragOverlay } from '@dnd-kit/react'
import { Accessibility, Feedback, PointerActivationConstraints, PointerSensor, type Draggable } from '@dnd-kit/dom'
import { HugeiconsIcon } from '@hugeicons/react'
import { AlertCircleIcon, Attachment01Icon, MailOpen01Icon, QuillWrite01Icon, Tick02Icon, UserMultiple02Icon } from '@hugeicons/core-free-icons'
import type { Account, AttachmentPolicy, OpenPgpSendOptions, SmimeSendOptions, SenderIdentity } from '@/generated/accounts'
import { Alert, AlertDescription } from '@/components/ui/alert'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { IS_MAC, MOD_KEY } from '@/features/mail/shortcuts'
import { normalizeThreadSubject } from '@/features/mail/format'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar } from '@/features/accounts/account-mark'
import { canSend } from '@/features/accounts/account-status'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { Spinner } from '@/components/ui/spinner'
import { toast } from '@/components/ui/toast'
import { supports, transport } from '@/lib/host'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { randomUuid } from '@/lib/uuid'
import { mergeRecipients, type Recipient } from './address-parse'
import {
  ComposerContactsSidebar,
  SidebarContactDragPreview,
  useComposerContactsOpen,
  type SidebarContactDragData,
} from './composer-contacts-sidebar'
import { RecipientField, type RecipientDragData, type RecipientDropData, type RecipientFieldHandle, type RecipientRow } from './recipient-field'
import { RowToggle } from './row-toggle'
import { SendButton, type SendButtonHandle } from './send-button'
import { useAppMenuCommands } from '@/features/app-menu/commands'
import { currentMenuWindow, forwardMenuCommand } from '@/features/app-menu/desktop'
import { requestSettings } from '@/features/settings/settings-requests'
import { useSignatures } from '@/features/settings/signature-queries'
import { resolveEffectiveSignatureId } from '@/features/settings/signature-defaults'
import { useSettings, useUpdateContactAutoSave } from '@/features/settings/settings-queries'
import { useContactDirectory } from '@/features/contacts/contact-directory'
import { draftHtmlIsEmpty, extractSignatureBlock } from './draft-html'
import { draftMentionsAttachment, foldsReplyQuote } from './reply-quote'
import { AttachmentBar } from './attachment-bar'
import type { MailBodyEditorHandle } from './mail-body-editor'
import { clipboardMayContainFiles } from './mail-body-editor-schema'
import { DraftUnsavedError, fieldsAreBlank, useDraftEditor, type SaveStatus } from './use-draft-editor'
import { ScheduleSendMenu } from './schedule-send-menu'
import { WatchReplyMenu } from './watch-reply-menu'
import { TemplateMenu } from './template-menu'
import { useTemplateFollow } from './use-template-follow'
import { useTemplates } from '@/features/settings/template-queries'
import { pendingVariableCount } from './template-variables'
import { useMailBodyEditor } from './mail-body-editor-loader'
import { useBodyFocus } from './use-body-focus'
import { SenderPicker, type SenderChoice } from './sender-picker'
import { useIdentities } from '@/features/accounts/identity-queries'
import { aliasCredentialIssue, resolveSenderIdentity } from '@/lib/sender-identities'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { FileDropOverlay } from './file-drop-overlay'
import { OpenPgpMissingKeys, OpenPgpSendMenu } from './openpgp-send'
import { useComposeOpenPgp } from './use-compose-openpgp'
import { useComposeSmime } from './use-compose-smime'
import { SmimeMissingCertificates, SmimeSendMenu } from './smime-send'
import { useFileDrop, type FileDrop } from './use-file-drop'

/** What the window around the composer needs from it when closing. */
export type ComposerController = {
  /** Writes pending edits; `ok` is false when something stays unsaved. */
  flush: () => Promise<{ ok: boolean }>
  /** True when recipients, subject and body are all empty. */
  isEmpty: () => boolean
  /**
   * Whether the draft's content has been loaded. Before that `isEmpty` is false
   * (nothing is known), so a host leaving early can tell "not loaded" from "has content".
   */
  isLoaded: () => boolean
  /** Whether the content differs from what the window opened with. */
  hasChanges: () => boolean
  /** Whether edits are still waiting to be written, currently saving, or failed to save. */
  hasUnsavedChanges?: () => boolean
  /** Local input kept for copying after a remote deletion, even before the next render. */
  hasRemovedInput?: () => boolean
  /** Writes the content the window opened with back to the draft. */
  restoreBaseline: () => Promise<void>
  /** Deletes the draft (not while the send queue holds it). */
  discard: () => Promise<void>
  /** The draft is queued, being discarded on the Web, or gone. */
  isReadOnly: () => boolean
  /** Current unconfirmed scheduled send time as an ISO string, or null when sending immediately. */
  getScheduledAt: () => string | null
}

type ComposerProps = {
  client: MailxClient
  draftId: string
  accounts: Account[]
  /** The subject as typed, for the window title. */
  onSubjectChange?: (subject: string) => void
  /** The draft was queued; the host closes its window. */
  onSent: () => void
  /** The draft was deleted on request; the host closes its window. */
  onDiscarded: () => void
  controllerRef?: Ref<ComposerController>
  /**
   * Host controls for the top-right corner of the header (e.g. "open in a new
   * window" and "close" when the composer sits in the main window). Shown both
   * expanded and collapsed, right of the MCP / AI note.
   */
  headerActions?: ReactNode
  /** Files dropped anywhere on the window count (a composer window); otherwise only drops on the composer do. */
  dropAnywhere?: boolean
  /** Opens the assistant's island about this draft, from writing help ("继续问"); the inline composer only. */
  onAskAi?: () => void
  /** Optional initial scheduled send ISO timestamp carried when popping out an inline composer. */
  initialScheduledAt?: string | null
}

type ValidationKey = 'composer:validation.recipientsRequired' | 'composer:validation.invalidRecipients' | 'composer:validation.senderUnavailable' | 'composer:validation.receiveOnly' | 'composer:validation.credentials' | 'composer:validation.aliasCredentials' | 'composer:validation.unsaved' | 'composer:validation.alreadyQueued' | 'composer:schedule.pastError' | 'composer:schedule.tooFarError' | 'composer:watchReply.pastError' | 'composer:watchReply.tooFarError' | 'composer:openpgp.blocked' | 'composer:openpgp.statusFailed' | 'composer:openpgp.noSenderKey' | 'composer:smime.blocked' | 'composer:smime.noIdentity' | 'composer:smime.statusFailed'
type ComposerProblem = { key: ValidationKey | 'composer:draft.updateUnverified' } | { cause: unknown }

const STATUS_TEXT: Record<SaveStatus, string> = { idle: '', get saved() { return t('composer:save.saved') }, get saving() { return t('composer:save.saving') }, get failed() { return t('composer:save.failed') } }

/** Local-part markers the core excludes from contacts and suggestions. */
const NO_REPLY_LOCAL = ['noreply', 'no-reply', 'donotreply', 'do-not-reply', 'mailer-daemon', 'postmaster']
function isNoReplyAddress(address: string) {
  const local = address.trim().toLowerCase().split('@')[0] ?? ''
  return NO_REPLY_LOCAL.some((pattern) => local.includes(pattern))
}

/**
 * The writing surface: sender, recipients, subject, rich-text body and the bottom
 * bar. It knows nothing about windows, so the same component can later sit in the
 * main window's island (sending.md section 2). Closing and window titles belong to
 * the host, which reaches in through `controllerRef`.
 */
export function Composer({ client, draftId, accounts, onSubjectChange, onSent, onDiscarded, controllerRef, headerActions, onAskAi, initialScheduledAt = null, dropAnywhere = false }: ComposerProps) {
  useTranslation('composer')
  // Also load on mount for other hosts, independently of the draft's response.
  const { Component: MailBodyEditor, failed: editorLoadFailed, retry: retryEditor } = useMailBodyEditor()
  const [error, setError] = useState<ComposerProblem | null>(null)
  const clearSaveError = () => {
    setError((current) => {
      if (!current || !('key' in current)) return current
      return current.key === 'composer:validation.unsaved' || current.key === 'composer:draft.updateUnverified' ? null : current
    })
  }
  const editor = useDraftEditor(client, draftId, (notice) => {
    if (notice.kind === 'saved') clearSaveError()
    else if (notice.kind === 'conflict') toast.info(t('composer:notice.conflict'), { get description() { return t('composer:notice.conflictDescription') } })
    else if (notice.kind === 'conflictKept') toast.info(t('composer:notice.conflictKept'))
    else toast.info(t('composer:notice.locked'))
  })
  const { fields } = editor
  const [showCc, setShowCc] = useState(false)
  const [showBcc, setShowBcc] = useState(false)
  const [targetRow, setTargetRow] = useState<RecipientRow>('to')
  const [contactsOpen, setContactsOpen, toggleContacts] = useComposerContactsOpen()
  const [activeSidebarDrag, setActiveSidebarDrag] = useState<SidebarContactDragData | null>(null)
  const [composerWidth, setComposerWidth] = useState(0)
  const [discardToken, setDiscardToken] = useState<number | null>(null)
  const confirmDiscard = discardToken === editor.changeToken && !editor.readOnly
  const [reloadToken, setReloadToken] = useState<number | null>(null)
  const confirmReload = reloadToken === editor.changeToken && !editor.readOnly && editor.status === 'failed'
  const [busy, setBusy] = useState(false)
  const [scheduledAt, setScheduledAt] = useState<Date | null>(() => {
    if (!initialScheduledAt) return null
    const parsed = new Date(initialScheduledAt)
    return Number.isNaN(parsed.getTime()) || parsed.getTime() <= Date.now() ? null : parsed
  })
  const [watchReplyAt, setWatchReplyAt] = useState<Date | null>(null)
  const settingsQuery = useSettings(client)
  const weekStartsOn = settingsQuery.data?.settings.appearance.weekStartsOn ?? 'monday'
  const contactDirectory = useContactDirectory()
  const updateContactAutoSave = useUpdateContactAutoSave(client)

  useImperativeHandle(controllerRef, () => ({
    flush: () => editor.flush(),
    isEmpty: () => editor.isEmpty(),
    isLoaded: () => editor.latest() !== null,
    hasChanges: () => editor.changed(),
    hasUnsavedChanges: () => editor.hasUnsavedChanges(),
    hasRemovedInput: editor.hasRemovedInput,
    restoreBaseline: () => editor.restoreBaseline(),
    discard: () => editor.remove(),
    isReadOnly: () => editor.isLocked() || !editor.isAvailable(),
    getScheduledAt: () => (scheduledAt ? scheduledAt.toISOString() : null),
  }), [editor, scheduledAt])

  useEffect(() => {
    if (fields) onSubjectChange?.(fields.subject)
  }, [fields, onSubjectChange])

  // A saved draft with Cc or Bcc recipients opens with those rows visible.
  // While the contacts sidebar targets Cc or Bcc, keep that row steadily visible.
  const ccVisible = showCc || (fields?.cc.length ?? 0) > 0 || (contactsOpen && targetRow === 'cc')
  const bccVisible = showBcc || (fields?.bcc.length ?? 0) > 0 || (contactsOpen && targetRow === 'bcc')
  const toRef = useRef<RecipientFieldHandle>(null)
  const ccRef = useRef<RecipientFieldHandle>(null)
  const bccRef = useRef<RecipientFieldHandle>(null)
  const rowRefs = useMemo(() => ({ to: toRef, cc: ccRef, bcc: bccRef }), [])
  const pendingFocus = useRef<RecipientRow | null>(null)
  const body = useBodyFocus()
  const leaveBody = body.leave
  const reducedMotion = usePrefersReducedMotion()
  // A reply opens with the body focused and so already folded: that first fold must not animate.
  const [userActed, setUserActed] = useState(false)
  const sendRef = useRef<SendButtonHandle>(null)
  const protectionRef = useRef<{ openpgp?: OpenPgpSendOptions; smime?: SmimeSendOptions }>({})
  // The reminder belongs to the content it was raised for: any edit or added file withdraws it.
  const [reminderAt, setReminderAt] = useState<string | null>(null)
  // Which reminder the row above the bar shows: a forgotten attachment, or template variables still empty.
  const [reminderKind, setReminderKind] = useState<{ kind: 'attachment' } | { kind: 'variables'; count: number }>({ kind: 'attachment' })

  const suggest = useCallback((query: string, limit?: number) => client.suggestContacts(query, limit, true), [client])
  // Addresses in any row are not suggested again, in any row.
  const taken = useMemo(() => new Set([...(fields?.to ?? []), ...(fields?.cc ?? []), ...(fields?.bcc ?? [])].map((item) => item.address.toLowerCase())), [fields?.to, fields?.cc, fields?.bcc])
  const account = useMemo(() => accounts.find((row) => row.id === fields?.accountId) ?? null, [accounts, fields?.accountId])

  // Focus a row once it is rendered and no longer inert (after opening it or expanding the header).
  const focusRow = useCallback((row: RecipientRow) => {
    setTargetRow(row)
    if (row === 'cc') setShowCc(true)
    if (row === 'bcc') setShowBcc(true)
    leaveBody()
    pendingFocus.current = row
  }, [leaveBody])
  useLayoutEffect(() => {
    const row = pendingFocus.current
    if (!row) return
    pendingFocus.current = null
    rowRefs[row].current?.focus()
  })

  // An emptied Cc or Bcc row folds away once focus leaves it.
  const rowFocus = useCallback((row: RecipientRow, focused: boolean) => {
    if (focused) {
      setTargetRow(row)
      leaveBody()
      if (row === 'cc') setShowCc(true)
      if (row === 'bcc') setShowBcc(true)
      return
    }
    const value = editor.latest()?.[row] ?? []
    if (value.length > 0) return
    if (row === 'cc') setShowCc(false)
    if (row === 'bcc') setShowBcc(false)
  }, [leaveBody, editor])

  const handleTargetRowChange = useCallback((nextRow: RecipientRow) => {
    setTargetRow(nextRow)
    leaveBody()
    const latest = editor.latest()
    if (nextRow !== 'cc' && (latest?.cc.length ?? 0) === 0 && !rowRefs.cc.current?.hasFocus()) {
      setShowCc(false)
    }
    if (nextRow !== 'bcc' && (latest?.bcc.length ?? 0) === 0 && !rowRefs.bcc.current?.hasFocus()) {
      setShowBcc(false)
    }
  }, [editor, leaveBody, rowRefs])

  const flushRecipientRows = useCallback((): Record<RecipientRow, Recipient[]> | null => {
    rowRefs.to.current?.flush()
    rowRefs.cc.current?.flush()
    rowRefs.bcc.current?.flush()
    const latest = editor.latest()
    if (!latest) return null
    return { to: latest.to, cc: latest.cc, bcc: latest.bcc }
  }, [editor, rowRefs])

  const applySidebarSingleRecipient = useCallback((person: Recipient, toRow: RecipientRow, allowToggleOff: boolean) => {
    if (editor.readOnly || !person.valid) return
    const key = person.address.trim().toLowerCase()
    if (!key) return
    const rows = flushRecipientRows()
    if (!rows) return
    const alreadyInTarget = rows[toRow].some((item) => item.address.trim().toLowerCase() === key)
    if (allowToggleOff && alreadyInTarget) {
      editor.update({ [toRow]: rows[toRow].filter((item) => item.address.trim().toLowerCase() !== key) })
      return
    }
    const patch: Partial<Record<RecipientRow, Recipient[]>> = {}
    for (const row of ['to', 'cc', 'bcc'] as const) {
      if (row === toRow) continue
      const filtered = rows[row].filter((item) => item.address.trim().toLowerCase() !== key)
      if (filtered.length !== rows[row].length) {
        patch[row] = filtered
        if (filtered.length === 0 && !rowRefs[row].current?.hasFocus()) {
          if (row === 'cc') setShowCc(false)
          if (row === 'bcc') setShowBcc(false)
        }
      }
    }
    if (alreadyInTarget && Object.keys(patch).length === 0) return
    patch[toRow] = mergeRecipients(rows[toRow], [person])
    editor.update(patch)
    if (toRow === 'cc') setShowCc(true)
    if (toRow === 'bcc') setShowBcc(true)
    setTargetRow(toRow)
  }, [editor, flushRecipientRows, rowRefs])

  const applySidebarGroupRecipients = useCallback((members: Recipient[], toRow: RecipientRow) => {
    if (editor.readOnly || members.length === 0) return
    const rows = flushRecipientRows()
    if (!rows) return
    const existing = new Set([
      ...rows.to,
      ...rows.cc,
      ...rows.bcc,
    ].map((item) => item.address.trim().toLowerCase()))
    const fresh = members.filter((member) => member.valid && !existing.has(member.address.trim().toLowerCase()))
    if (fresh.length === 0) return
    editor.update({ [toRow]: mergeRecipients(rows[toRow], fresh) })
    if (toRow === 'cc') setShowCc(true)
    if (toRow === 'bcc') setShowBcc(true)
    setTargetRow(toRow)
  }, [editor, flushRecipientRows])

  // Dragging a chip or its menu: the address leaves one row for another, once.
  const moveRecipient = useCallback((from: RecipientRow, index: number, to: RecipientRow) => {
    const latest = editor.latest()
    const item: Recipient | undefined = latest?.[from][index]
    if (!latest || !item || from === to) return
    const rest = latest[from].filter((_, position) => position !== index)
    editor.update({ [from]: rest, [to]: mergeRecipients(latest[to], [item]) })
    if (to === 'cc') setShowCc(true)
    if (to === 'bcc') setShowBcc(true)
    if (rest.length === 0 && !rowRefs[from].current?.hasFocus()) {
      if (from === 'cc') setShowCc(false)
      if (from === 'bcc') setShowBcc(false)
    }
  }, [editor, rowRefs])

  // Cmd/Ctrl+Alt+C and +B, matched by physical key: on macOS Option changes `key` (ç, ∫).
  const onShortcut = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.nativeEvent.isComposing || !(event.metaKey || event.ctrlKey) || !event.altKey || event.shiftKey) return
    // Ctrl+Alt is AltGr on many Windows layouts, where it types a character.
    if (event.nativeEvent.getModifierState?.('AltGraph')) return
    const row = event.code === 'KeyC' ? 'cc' : event.code === 'KeyB' ? 'bcc' : null
    if (!row || editor.readOnly || !fields) return
    event.preventDefault()
    event.stopPropagation()
    focusRow(row)
  }
  const accountId = fields?.accountId
  const [policy, setPolicy] = useState<AttachmentPolicy | null>(null)
  useEffect(() => {
    if (!accountId) return
    let current = true
    client.attachmentPolicy(accountId).then((next) => current && setPolicy(next), () => current && setPolicy(null))
    return () => { current = false }
  }, [client, accountId])

  // Every attachment command reports its failure in the bottom bar, like sending does.
  const {
    addAttachments,
    addClipboardAttachments,
    addAttachmentFile,
    addDroppedAttachments,
    addInlineImages,
    addInlineImageBytes,
    removeAttachment,
    applySignature,
  } = editor
  const signaturesQuery = useSignatures(client)
  const signaturesState = signaturesQuery.data
  const manualSignatureRef = useRef(false)
  const expectedSignatureRef = useRef<string | null | undefined>(undefined)
  // Capture the opening signature block HTML once the draft loads so we can tell if the user edited it.
  useEffect(() => {
    if (!fields || expectedSignatureRef.current !== undefined) return
    expectedSignatureRef.current = extractSignatureBlock(fields.bodyHtml)?.innerHtml ?? null
  }, [fields])

  const runAttachment = useCallback(async (command: () => Promise<unknown>) => {
    setError(null)
    try {
      await command()
    } catch (cause) {
      if (cause instanceof DraftUnsavedError) setError({ key: 'composer:validation.unsaved' })
      else if (transport === 'http' && clientFailureCode(cause) === 'transport') setError({ key: 'composer:draft.updateUnverified' })
      else setError({ cause })
    }
  }, [])

  const pickSignature = useCallback((signatureId: string | null) => {
    manualSignatureRef.current = true
    void runAttachment(async () => {
      const updated = await applySignature(signatureId)
      if (updated) {
        expectedSignatureRef.current = extractSignatureBlock(updated.bodyHtml)?.innerHtml ?? null
      }
    })
  }, [applySignature, runAttachment])

  const identities = useIdentities(client).data
  const ownAddresses = useMemo(() => new Set([
    ...accounts.map((row) => row.emailAddress.trim().toLowerCase()),
    ...(identities ?? []).map((identity) => identity.address.trim().toLowerCase()),
  ].filter(Boolean)), [accounts, identities])
  const [pendingWildcard, setPendingWildcard] = useState<SenderIdentity | null>(null)
  const wildcard = pendingWildcard && identities?.find((row) => row.isWildcard && row.id === pendingWildcard.id
    && row.accountId === pendingWildcard.accountId && row.address === pendingWildcard.address && (!row.hidden || pendingWildcard.hidden))
  if (pendingWildcard && !wildcard) setPendingWildcard(null)
  // OpenPGP needs every address the message reaches, automatic Bcc included.
  const openPgpIdentity = fields ? resolveSenderIdentity(identities ?? [], fields.accountId, fields.senderAddress) : undefined
  const openPgp = useComposeOpenPgp(client, fields?.accountId ?? '', fields?.senderAddress ?? null, fields
    ? [...fields.to, ...fields.cc, ...fields.bcc].filter((item) => item.valid).map((item) => item.address).concat(openPgpIdentity?.bcc ?? [])
    : [])
  const smime = useComposeSmime(client, fields?.accountId ?? '', fields?.senderAddress ?? null, fields
    ? [...fields.to, ...fields.cc, ...fields.bcc].filter((item) => item.valid).map((item) => item.address).concat(openPgpIdentity?.bcc ?? [])
    : [])
  const smimeMenu = { ...smime, setMode: (mode: typeof smime.mode) => {
    if (mode !== 'off') { openPgp.setEncrypt(false); openPgp.setSign(false) }
    smime.setMode(mode)
  } }
  const openPgpMenu = { ...openPgp,
    setEncrypt: (value: boolean) => { if (value) smime.setMode('off'); openPgp.setEncrypt(value) },
    setSign: (value: boolean) => { if (value) smime.setMode('off'); openPgp.setSign(value) },
  }
  const handleSenderChange = useCallback(({ accountId: nextAccountId, senderAddress }: SenderChoice) => {
    const current = editor.latest()
    editor.update({ accountId: nextAccountId, senderAddress })
    if (!current || manualSignatureRef.current || !signaturesState) return
    const currentBlock = extractSignatureBlock(current.bodyHtml)
    const currentInner = currentBlock?.innerHtml ?? null
    if (expectedSignatureRef.current !== undefined && currentInner !== expectedSignatureRef.current) return
    // A draft the app did not make and that carries no signature block of its
    // own (an edit-as-new draft, or one created with existing body/attachments)
    // keeps that content: switching the sender must not append a default
    // signature. Empty-body prefilled drafts (such as `mailto:?subject=...`)
    // still take the switched sender's default signature.
    const hasExistingContent =
      editor.sourceEmailId !== null
      || !draftHtmlIsEmpty(current.bodyHtml)
      || editor.attachments.length > 0
    if (
      editor.kind === 'new'
      && editor.templateStamp.fingerprint === null
      && currentBlock === null
      && hasExistingContent
    ) return
    // An alias's own signature setting comes first, then the account's, matching draft kind.
    const alias = resolveSenderIdentity(identities ?? [], nextAccountId, senderAddress)
    const nextDefaultId = resolveEffectiveSignatureId(signaturesState, nextAccountId, editor.kind, alias)
    const currentSigId = currentBlock?.signatureId || null
    if (nextDefaultId === currentSigId) return
    void runAttachment(async () => {
      const updated = await applySignature(nextDefaultId)
      if (updated) {
        expectedSignatureRef.current = extractSignatureBlock(updated.bodyHtml)?.innerHtml ?? null
      }
    })
  }, [applySignature, editor, identities, runAttachment, signaturesState])

  // An untouched draft's template follows its sender and recipients (sending.md section 17.10).
  const templatesState = useTemplates(client).data
  useTemplateFollow(editor, templatesState, !editor.readOnly, identities)

  // Signatures and templates share the Compose page of the settings.
  const openManageSignatures = useCallback(() => {
    if (currentMenuWindow() === 'main') {
      requestSettings({ section: 'compose' })
    } else {
      void forwardMenuCommand('signatures')
    }
  }, [])
  const openAiSettings = useCallback(() => {
    if (currentMenuWindow() === 'main') {
      requestSettings({ section: 'ai' })
    } else {
      void forwardMenuCommand('aiSettings')
    }
  }, [])
  const bodyRef = useRef<MailBodyEditorHandle | null>(null)
  const [missingImages, setMissingImages] = useState(0)
  // Each stored image is inserted where the cursor is once the host has given it a Content-ID.
  const insertPicked = useCallback(
    () => void runAttachment(async () => { bodyRef.current?.insertInlineImages(await addInlineImages()) }),
    [addInlineImages, runAttachment],
  )
  const loadPreview = useCallback((attachmentId: string) => client.inlineImagePreview(draftId, attachmentId), [client, draftId])

  const regularAttachments = editor.attachments.filter((item) => !item.inline).length
  const reminderKey = `${editor.changeToken}:${regularAttachments}`
  // The host's corner controls sit over the first header line; that line keeps clear of them.
  const [actionsWidth, setActionsWidth] = useState(0)
  const measureActions = useCallback((element: HTMLDivElement | null) => {
    if (!element) return
    const measure = () => setActionsWidth(element.offsetWidth)
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  const canAttach = Boolean(fields) && !editor.gone && !editor.problem && !editor.readOnly && !busy && !editor.attaching && !confirmDiscard
  const pasteClipboard = useCallback((files: File[]) => {
    if (!canAttach) return
    void runAttachment(async () => {
      if (supports('osClipboardFiles')) {
        const clip = await addClipboardAttachments()
        if (clip.matched) {
          if (clip.inserted.length > 0) bodyRef.current?.insertInlineImages(clip.inserted)
          if (clip.folders > 0) toast.info(t('composer:notice.foldersSkipped', { count: clip.folders }))
          return
        }
      }
      const regularFiles = files.filter((file) => !file.type.startsWith('image/'))
      const images = files.filter((file) => file.type.startsWith('image/'))
      // Regular attachments run before inline images so inline cleanup never drops a newly inserted image.
      for (const file of regularFiles) await addAttachmentFile(file)
      for (const file of images) {
        try {
          bodyRef.current?.insertInlineImages(await addInlineImageBytes(file))
        } catch (cause) {
          // The host path already attaches images the body refuses (for example SVG); match it when only bytes are available.
          if (clientFailureCode(cause) !== 'unsupportedImage') throw cause
          await addAttachmentFile(file)
        }
      }
    })
  }, [addAttachmentFile, addClipboardAttachments, addInlineImageBytes, canAttach, runAttachment])
  const attach = () => runAttachment(addAttachments)
  useAppMenuCommands({ attach: { run: attach, enabled: canAttach } })

  const closeContactsSidebar = useCallback(() => {
    setContactsOpen(false)
    const latest = editor.latest()
    if ((latest?.cc.length ?? 0) === 0 && !rowRefs.cc.current?.hasFocus()) {
      setShowCc(false)
      if (targetRow === 'cc') setTargetRow('to')
    }
    if ((latest?.bcc.length ?? 0) === 0 && !rowRefs.bcc.current?.hasFocus()) {
      setShowBcc(false)
      if (targetRow === 'bcc') setTargetRow('to')
    }
  }, [editor, rowRefs, setContactsOpen, targetRow])

  const handleToggleContacts = useCallback(() => {
    if (contactsOpen) closeContactsSidebar()
    else toggleContacts()
  }, [closeContactsSidebar, contactsOpen, toggleContacts])

  // Files dragged from the OS (sending.md section 16.9): the host keeps the paths, the page says where they go.
  const regionRef = useRef<HTMLElement>(null)
  const composerReady = Boolean(fields) && !editor.gone && !editor.problem
  useLayoutEffect(() => {
    if (!composerReady) return
    const node = regionRef.current
    if (!node) return
    const update = () => setComposerWidth(Math.floor(node.clientWidth))
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? node.clientWidth
      setComposerWidth(Math.floor(width))
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [composerReady])
  const dropFiles = useCallback((drop: FileDrop | { dropId: string; folders: number; placement: null }) => {
    if (drop.folders > 0) toast.info(t('composer:notice.foldersSkipped', { count: drop.folders }))
    if (!drop.placement) return
    void runAttachment(async () => {
      const { inserted, attachedInstead } = await addDroppedAttachments(drop.dropId, drop.placement)
      if (drop.placement === 'inline') bodyRef.current?.insertInlineImages(inserted, drop.position)
      if (attachedInstead > 0) toast.info(t('composer:notice.imagesAttachedInstead', { count: attachedInstead }))
    })
  }, [addDroppedAttachments, runAttachment])
  const dropPreview = useFileDrop({
    client,
    enabled: canAttach,
    anywhere: dropAnywhere,
    regionRef,
    bodyRef,
    onDrop: dropFiles,
  })

  if (editor.gone && !editor.showRemovedInput) {
    return (
      <Empty className="h-full">
        <EmptyHeader>
          <EmptyMedia variant="icon"><HugeiconsIcon icon={MailOpen01Icon} /></EmptyMedia>
          <EmptyTitle>{t('composer:draft.gone')}</EmptyTitle>
          <EmptyDescription>{t('composer:draft.goneWindowDescription')}</EmptyDescription>
        </EmptyHeader>
        {transport === 'http' && headerActions}
      </Empty>
    )
  }
  if (editor.problem) {
    return (
      <Empty className="h-full">
        <EmptyHeader>
          <EmptyTitle>{t('composer:draft.openFailed')}</EmptyTitle>
          <EmptyDescription className="select-text">{errorText(editor.problem)}</EmptyDescription>
        </EmptyHeader>
        <Button variant="outline" onClick={() => void editor.reload()}>{t('composer:action.retry')}</Button>
        {transport === 'http' && headerActions}
      </Empty>
    )
  }
  if (!fields) {
    return <div role="status" aria-label={t('composer:draft.opening')} className="flex flex-1 items-center justify-center"><Spinner className="size-5" /></div>
  }

  const readOnly = editor.readOnly
  const hasInvalid = [...fields.to, ...fields.cc, ...fields.bcc].some((item) => !item.valid)
  const templateFiles = editor.attachments.filter((item) => !item.inline && item.fromTemplate).length
  const empty = fieldsAreBlank(fields, editor.templateStamp, editor.kind, templateFiles) && regularAttachments === templateFiles
  const activeSignatureBlock = extractSignatureBlock(fields.bodyHtml)
  const activeSignatureId = activeSignatureBlock?.signatureId || null
  const activeSignature = signaturesState?.signatures.find((item) => item.id === activeSignatureId) ?? null

  // First press of the send button: check, save, and hand back the saved revision.
  // "仍要发送" runs it again without the forgotten-attachment and empty-variable checks.
  const prepare = async ({ skipAttachmentCheck = false, skipVariableCheck = false } = {}): Promise<number | null> => {
    if (!editor.isAvailable()) return null
    setError(null)
    setReminderAt(null)
    const latest = editor.latest()
    if (!latest) return null
    setMissingImages(0)
    const all = [...latest.to, ...latest.cc, ...latest.bcc]
    if (all.length === 0) {
      setError({ key: 'composer:validation.recipientsRequired' })
      return null
    }
    if (all.some((item) => !item.valid)) {
      setError({ key: 'composer:validation.invalidRecipients' })
      return null
    }
    const sender = accounts.find((row) => row.id === latest.accountId)
    if (!sender) {
      setError({ key: 'composer:validation.senderUnavailable' })
      return null
    }
    const authentication = sender.authentication
    const identity = resolveSenderIdentity(identities ?? [], sender.id, latest.senderAddress)
    if (latest.senderAddress && !identity) {
      setError({ key: 'composer:validation.senderUnavailable' })
      return null
    }
    // A receive-only mailbox (POP3 without SMTP, or the local container) has no
    // outgoing server at all, so it is not a credential problem to fix here.
    if (!canSend(sender) && !identity?.smtp) {
      setError({ key: 'composer:validation.receiveOnly' })
      return null
    }
    const usable = identity?.smtp ? aliasCredentialIssue(identity.smtp) === null : authentication.kind === 'ewsNtlm'
      ? authentication.credential.trust === 'trusted' && authentication.credential.passwordConfigured
      : authentication.kind === 'local'
        ? false
        : authentication.kind === 'pop3'
          ? authentication.smtp?.trust === 'trusted' && authentication.smtp.credentialConfigured
          : authentication.smtp.trust === 'trusted' && (authentication.kind === 'password' ? authentication.smtp.passwordConfigured : authentication.state === 'connected' && authentication.smtp.credentialConfigured)
    if (!usable) {
      setError({ key: identity?.smtp ? 'composer:validation.aliasCredentials' : 'composer:validation.credentials' })
      return null
    }
    if (scheduledAt !== null) {
      const nowMs = Date.now()
      if (scheduledAt.getTime() <= nowMs + 5_000) {
        setError({ key: 'composer:schedule.pastError' })
        return null
      }
      if (scheduledAt.getTime() > nowMs + 366 * 86_400_000) {
        setError({ key: 'composer:schedule.tooFarError' })
        return null
      }
    }
    if (watchReplyAt !== null) {
      const baseMs = scheduledAt ? scheduledAt.getTime() : Date.now()
      if (watchReplyAt.getTime() <= baseMs + 5_000) {
        setError({ key: 'composer:watchReply.pastError' })
        return null
      }
      if (watchReplyAt.getTime() > baseMs + 366 * 86_400_000) {
        setError({ key: 'composer:watchReply.tooFarError' })
        return null
      }
    }
    // Encrypted mail is never sent to someone who cannot read it, nor silently
    // in plain text: the check reads the status afresh and fails closed.
    const openPgpCheck = await openPgp.check()
    if (!editor.isAvailable()) return null
    if (!openPgpCheck) {
      setError({ key: 'composer:openpgp.statusFailed' })
      return null
    }
    if (openPgpCheck.options && !openPgpCheck.status.senderKey) {
      setError({ key: 'composer:openpgp.noSenderKey' })
      return null
    }
    if (openPgpCheck.options?.encrypt && openPgpCheck.status.recipients.some((recipient) => recipient.fingerprint === null)) {
      setError({ key: 'composer:openpgp.blocked' })
      return null
    }
    const smimeCheck = await smime.check()
    if (!editor.isAvailable()) return null
    if (smimeCheck.error) {
      setError({ key: `composer:smime.${smimeCheck.error === 'identity' ? 'noIdentity' : smimeCheck.error === 'recipients' ? 'blocked' : 'statusFailed'}` })
      return null
    }
    protectionRef.current = smimeCheck.options ? { smime: smimeCheck.options }
      : openPgpCheck.options ? { openpgp: openPgpCheck.options } : {}
    if (!skipAttachmentCheck && regularAttachments === 0
      && draftMentionsAttachment(latest, editor.kind)) {
      setReminderKind({ kind: 'attachment' })
      setReminderAt(reminderKey)
      return null
    }
    const { ok } = await editor.flush()
    if (!editor.isAvailable() || editor.isLocked()) return null
    if (!ok) {
      setError({ key: 'composer:validation.unsaved' })
      return null
    }
    // Saving fills in what it can (a recipient now exists); what is left still waits for the user.
    const pending = skipVariableCheck ? 0 : pendingVariableCount(editor.latest()?.bodyHtml ?? '')
    if (pending > 0) {
      setReminderKind({ kind: 'variables', count: pending })
      setReminderAt(reminderKey)
      return null
    }
    // Pictures whose attachment is gone are left out of the sent mail; say so, but let the send go on.
    const present = new Set(editor.attachments.filter((item) => item.inline).map((item) => item.contentId))
    const referenced = new DOMParser().parseFromString(latest.bodyHtml, 'text/html').querySelectorAll('img[src^="cid:"]')
    setMissingImages([...referenced].filter((image) => !present.has((image.getAttribute('src') ?? '').slice('cid:'.length))).length)
    return editor.revision()
  }

  // Second press: queue at the revision that was saved when the button asked.
  const send = async (expectedRevision: number) => {
    if (!editor.isAvailable()) return
    if (scheduledAt && scheduledAt.getTime() <= Date.now()) {
      setError({ key: 'composer:schedule.pastError' })
      return
    }
    if (watchReplyAt && watchReplyAt.getTime() <= (scheduledAt ? scheduledAt.getTime() : Date.now())) {
      setError({ key: 'composer:watchReply.pastError' })
      return
    }
    setBusy(true)
    const lockAtSend = editor.lockVersion()
    try {
      // Exactly what the send check approved.
      const protection = protectionRef.current
      const watchOption = watchReplyAt ? { watchReplyUntil: watchReplyAt.toISOString() } : {}
      await client.queueSend(
        scheduledAt
          ? { draftId, expectedRevision, clientMutationId: randomUuid(), scheduledAt: scheduledAt.toISOString(), ...watchOption, ...protection }
          : { draftId, expectedRevision, clientMutationId: randomUuid(), ...watchOption, ...protection },
      )
      if (!editor.isAvailable()) return
      onSent()
    } catch (cause) {
      if (!editor.isAvailable()) return
      const code = clientFailureCode(cause)
      if (code === 'conflict') {
        toast.info(t('composer:notice.conflictBeforeSend'))
        await editor.reload()
      } else if (code === 'draftLocked') {
        if (editor.markLocked(lockAtSend)) setError({ key: 'composer:validation.alreadyQueued' })
      } else setError({ cause })
    } finally {
      if (editor.isAvailable()) setBusy(false)
    }
  }

  const discard = async () => {
    // A conflict can replace the draft before React retires the old dialog.
    // Only the editor snapshot currently on screen can authorize a discard.
    if (!editor.isAvailable() || editor.isLocked() || editor.latest() !== fields) return
    setDiscardToken(null)
    setBusy(true)
    try {
      await editor.remove()
      if (!editor.isAvailable()) return
      onDiscarded()
    } catch (cause) {
      if (!editor.isAvailable()) return
      setError({ cause })
    } finally {
      if (editor.isAvailable()) setBusy(false)
    }
  }

  const failedSave = editor.status === 'failed'
  const retrySave = () => {
    if (editor.hasSaveConflict()) setReloadToken(editor.changeToken)
    else editor.retry()
  }
  const reloadConflict = async () => {
    if (!confirmReload || !editor.hasSaveConflict() || editor.isLocked() || editor.latest() !== fields) return
    setReloadToken(null)
    setBusy(true)
    try {
      const loaded = await editor.reload('saveConflict')
      if (loaded) clearSaveError()
      else if (editor.isAvailable()) toast.error(t('composer:draft.reloadFailed'))
    } finally {
      setBusy(false)
    }
  }
  const problemText = error ? ('key' in error ? t(error.key) : errorText(error.cause)) : null
  const recipients = [...fields.to, ...fields.cc, ...fields.bcc]
  const composePrefs = settingsQuery.data?.settings.compose
  const hasNewRecipient = recipients.some((recipient) => {
    const address = recipient.address.trim().toLowerCase()
    return recipient.valid && address !== '' && !ownAddresses.has(address) && !isNoReplyAddress(address) && !contactDirectory.nameFor(address)
  })
  // Non-blocking reminder under the header; never blocks sending.
  const showAutoSaveHint = !readOnly && contactDirectory.ready && settingsQuery.isSuccess
    && !(composePrefs?.autoSaveContacts ?? false)
    && !(composePrefs?.autoSaveContactsPromptDismissed ?? false)
    && hasNewRecipient
  const updateAutoSavePreference = (change: { autoSaveContacts?: boolean; autoSaveContactsPromptDismissed?: boolean }) => {
    updateContactAutoSave.mutate(change, {
      onSuccess: () => {
        if (change.autoSaveContacts) toast.success(t('composer:notice.autoSaveContactsOn'))
      },
      onError: (cause) => toast.error(t('composer:notice.autoSaveContactsFailed'), { description: errorText(cause) }),
    })
  }
  // Settings -> Sending -> Writing; on unless the user turned the fold off.
  // Keep recipient rows open while the contacts sidebar is open or a contact is being dragged.
  const collapseHeader = composePrefs?.collapseHeader ?? true
  const collapsed = collapseHeader && !contactsOpen && !activeSidebarDrag && body.active && recipients.length > 0 && !hasInvalid && !error && !wildcard
  const contactsMode: 'docked' | 'overlay' = composerWidth === 0 || composerWidth >= 680 ? 'docked' : 'overlay'
  const rowByAddress = new Map<string, RecipientRow>()
  for (const item of fields.to) rowByAddress.set(item.address.trim().toLowerCase(), 'to')
  for (const item of fields.cc) {
    const key = item.address.trim().toLowerCase()
    if (!rowByAddress.has(key)) rowByAddress.set(key, 'cc')
  }
  for (const item of fields.bcc) {
    const key = item.address.trim().toLowerCase()
    if (!rowByAddress.has(key)) rowByAddress.set(key, 'bcc')
  }
  const report = reportFailureTo(client)
  const senderIdentity = resolveSenderIdentity(identities ?? [], fields.accountId, fields.senderAddress)
  const autoBcc = senderIdentity?.bcc ?? []
  const reminder = reminderAt === reminderKey && !error && !hasInvalid
  const summaryText = summaryRecipients(fields)
  const summary = headerSummary(account?.displayName ?? fields.accountId, summaryText)
  const grid = cn('grid', userActed && !reducedMotion && 'transition-[grid-template-rows] duration-150 ease-out')
  const acted = () => { if (!userActed) setUserActed(true) }
  const origin = editor.origin === 'mcp' ? t('composer:draft.createdViaMcp') : editor.origin === 'ai' ? t('composer:draft.createdViaAi') : null
  const recipientRow = (row: RecipientRow, label: string, extra: Partial<Parameters<typeof RecipientField>[0]> = {}) => (
    <RecipientField
      label={label}
      value={fields[row]}
      disabled={readOnly}
      row={row}
      fieldRef={rowRefs[row]}
      onTextInput={transport === 'http' ? editor.invalidatePendingRead : undefined}
      onChange={(next) => editor.update({ [row]: next })}
      onMove={(index, to) => moveRecipient(row, index, to)}
      onFocusChange={(focused) => rowFocus(row, focused)}
      suggest={suggest}
      exclude={taken}
      {...extra}
    />
  )
  // Keep room for retry before a Web save fails. On narrow surfaces the
  // status and actions can move together onto a line below the tools.
  const web = transport === 'http'
  const status = editor.gone ? 'gone' : editor.queueLocked ? 'locked' : editor.status
  const draftActions = (
    <>
      <div className={cn(
        'flex items-center text-xs',
        web ? 'min-w-min grow shrink-0 basis-22 gap-0.5 [&:lang(en)]:basis-30' : 'min-w-0 flex-1 gap-2',
      )}>
        <span
          role="status"
          aria-live="polite"
          data-status={status}
          className={cn(
            'inline-flex h-6 shrink-0 items-center',
            web ? 'min-w-12 whitespace-nowrap' : 'min-w-20',
            failedSave && !readOnly ? 'text-destructive' : 'text-muted-foreground',
          )}
        >
          <span key={status} className="animate-in duration-150 fade-in-0 motion-reduce:animate-none">
            {status === 'gone' ? t('composer:draft.gone') : status === 'locked' ? t('composer:draft.queued') : STATUS_TEXT[status]}
          </span>
        </span>
        {failedSave && !readOnly && <Button type="button" variant="ghost" size="xs" disabled={web && busy} onClick={retrySave}>{t('composer:action.retry')}</Button>}
        {missingImages > 0 && !error && !hasInvalid && (
          <span role="status" className="truncate text-muted-foreground">{t('composer:notice.missingImages', { count: missingImages })}</span>
        )}
        {(error || hasInvalid) && (
          <span role="alert" className="flex min-w-0 items-center gap-1 text-destructive">
            <HugeiconsIcon icon={AlertCircleIcon} className="size-3.5 shrink-0" />
            <span className="truncate" title={problemText ?? undefined}>{problemText ?? t('composer:validation.invalidAddress')}</span>
          </span>
        )}
      </div>
      <Button type="button" variant="ghost" className="h-8 px-3 text-sm" disabled={readOnly || busy || editor.attaching}
        onClick={() => (empty ? void discard() : setDiscardToken(editor.changeToken))}>
        {t('composer:action.discard')}</Button>
      <SendButton
        subjectEmpty={!fields.subject.trim()}
        scheduled={scheduledAt !== null}
        disabled={readOnly || busy || editor.attaching || confirmDiscard || Boolean(wildcard)}
        resetToken={`${wildcard?.id ?? ''}:${editor.changeToken}:${scheduledAt?.getTime() ?? 0}:${watchReplyAt?.getTime() ?? 0}:${openPgp.encrypt}:${openPgp.sign}:${smime.mode}:${smime.digest}:${smime.cipher}`}
        onPrepare={prepare}
        onConfirm={send}
        controlRef={sendRef}
      />
    </>
  )
  return (
    <section ref={regionRef} aria-label={t('composer:field.compose')} data-slot="composer" className="relative flex min-h-0 flex-1 flex-row overflow-hidden"
      onPointerDownCapture={acted} onKeyDownCapture={(event) => { acted(); onShortcut(event) }}
      onPaste={(event) => {
        if (event.defaultPrevented || !canAttach) return
        const target = event.target instanceof Element
          ? event.target
          : event.target instanceof Node
            ? event.target.parentElement
            : null
        if (target?.closest('input, textarea, [contenteditable="true"], [contenteditable=""]')) return
        if (!clipboardMayContainFiles(event.clipboardData, supports('osClipboardFiles'))) return
        event.preventDefault()
        pasteClipboard(Array.from(event.clipboardData?.files ?? []))
      }}>
      <DragDropProvider
        sensors={[PointerSensor.configure({ activationConstraints: dragActivation, preventActivation: preventChipDrag })]}
        plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility).map((plugin) => plugin === Feedback ? Feedback.configure({ dropAnimation: null }) : plugin)}
        onDragStart={({ operation: { source } }) => {
          const data = source?.data as RecipientDragData | SidebarContactDragData | undefined
          if (data && 'kind' in data && data.kind === 'sidebar-recipients') {
            setActiveSidebarDrag(data)
          }
        }}
        onDragEnd={(event) => {
          setActiveSidebarDrag(null)
          const source = event.operation.source?.data as RecipientDragData | SidebarContactDragData | undefined
          const target = event.operation.target?.data as RecipientDropData | undefined
          if (event.canceled || !source || !target) return
          if ('kind' in source) {
            if (source.kind === 'sidebar-recipients') {
              if (source.isGroup) applySidebarGroupRecipients(source.recipients, target.row)
              else if (source.recipients[0]) applySidebarSingleRecipient(source.recipients[0], target.row, false)
            }
            return
          }
          moveRecipient(source.row, source.index, target.row)
        }}
      >
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-col gap-0.5 px-3 pt-3">
        {(editor.gone || editor.queueLocked) && (
          <Alert className="mb-2" role="status">
            <AlertDescription>{editor.gone ? t('composer:draft.goneWindowDescription') : t('composer:draft.lockedDescription')}</AlertDescription>
          </Alert>
        )}
        <div className="relative" style={{ '--composer-actions': `${actionsWidth}px` } as React.CSSProperties}>
          {/* Sender and recipients fold into one summary line while the user writes the body (sending.md section 17.2). */}
          <div className={cn(grid, collapsed ? 'grid-rows-[0fr]' : 'grid-rows-[1fr]')} data-slot="composer-header-rows" data-collapsed={collapsed || undefined}>
            <div className="flex min-h-0 flex-col gap-0.5 overflow-hidden" inert={collapsed}>
                <div className="relative flex items-center gap-2 rounded-lg py-1 pl-2 pr-[calc(var(--composer-actions,0px)+0.5rem)]">
                  {account?.color && (
                    <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0 h-4 w-[3px] -translate-y-1/2" />
                  )}
                  <span id="composer-from-label" className="w-14 shrink-0 text-xs leading-6 text-muted-foreground">{t('composer:field.from')}</span>
                  <div className="-ml-2 flex min-w-0 flex-1 flex-col items-start gap-0.5">
                    <SenderPicker accounts={accounts} identities={identities} value={{ accountId: fields.accountId, senderAddress: fields.senderAddress }}
                      current={senderIdentity} wildcard={wildcard ?? undefined} onWildcardChange={setPendingWildcard}
                      disabled={readOnly} labelId="composer-from-label" onChange={handleSenderChange} onFocus={leaveBody} />
                    {!wildcard && !collapsed && autoBcc.length > 0 && (
                      <Tooltip>
                        <TooltipTrigger type="button" className="max-w-full truncate rounded px-2 text-left text-xs text-muted-foreground focus-visible:outline-ring">
                          {autoBcc.length === 1 ? t('composer:field.autoBccAddress', { address: autoBcc[0] })
                            : t('composer:field.autoBccCount', { count: autoBcc.length })}
                        </TooltipTrigger>
                        <TooltipContent className="block break-all">{autoBcc.join(', ')}</TooltipContent>
                      </Tooltip>
                    )}
                  </div>
                  {origin && <span className="shrink-0 truncate text-xs text-muted-foreground">{origin}</span>}
                </div>
                {recipientRow('to', t('composer:field.to'), {
                  autoFocus: fields.to.length === 0 && !fields.subject,
                  trailing: (!ccVisible || !bccVisible) && (
                    <>
                      {!ccVisible && <RowToggle row="cc" label={t('composer:field.cc')} tip={t('composer:field.ccShortcut', { mod: MOD_KEY })} disabled={readOnly} onOpen={() => focusRow('cc')} />}
                      {!bccVisible && <RowToggle row="bcc" label={t('composer:field.bcc')} tip={t('composer:field.bccShortcut', { mod: MOD_KEY })} disabled={readOnly} onOpen={() => focusRow('bcc')} />}
                    </>
                  ),
                })}
                {ccVisible && recipientRow('cc', t('composer:field.cc'))}
                {bccVisible && recipientRow('bcc', t('composer:field.bcc'))}
            </div>
          </div>
          <div className={cn(grid, collapsed ? 'grid-rows-[1fr]' : 'grid-rows-[0fr]')}>
            <div className="min-h-0 overflow-hidden" inert={!collapsed}>
              <button
                type="button"
                data-slot="composer-header-summary"
                aria-label={t('composer:header.expand', { summary })}
                onClick={() => focusRow('to')}
                className="relative flex w-full min-w-0 items-center gap-2 rounded-lg py-1 pl-2 pr-[calc(var(--composer-actions,0px)+0.5rem)] text-left outline-none transition-colors hover:bg-muted/30 focus-visible:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring/30 motion-reduce:transition-none"
              >
                {account?.color && (
                  <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0 h-4 w-[3px] -translate-y-1/2" />
                )}
                <span aria-hidden="true" className="w-14 shrink-0 text-xs leading-6 text-muted-foreground">{t('composer:field.from')}</span>
                <span aria-hidden="true" className="flex min-w-0 flex-1 items-center gap-1.5 text-sm">
                  {account && <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} showColorRing={false} className="size-5 text-[10px]" />}
                  <span className="max-w-[45%] shrink-0 truncate">{account?.displayName}</span>
                  <span className="shrink-0 text-muted-foreground">→</span>
                  <span className="min-w-0 truncate">{summaryText}</span>
                </span>
                {origin && <span aria-hidden="true" className="shrink-0 truncate text-xs text-muted-foreground">{origin}</span>}
              </button>
            </div>
          </div>
          <div ref={measureActions} data-slot="composer-header-actions" className="absolute top-0.5 right-0 flex items-center gap-0.5">
            <IconButton
              label={t('composer:contacts.toggle')}
              aria-pressed={contactsOpen}
              className={contactsOpen ? 'bg-accent text-accent-foreground' : undefined}
              onClick={handleToggleContacts}
            >
              <HugeiconsIcon icon={UserMultiple02Icon} />
            </IconButton>
            {headerActions}
          </div>
        </div>
        <div className="flex items-center gap-2 rounded-lg px-2 py-1 transition-colors focus-within:bg-muted/50 hover:bg-muted/30 motion-reduce:transition-none">
          <label htmlFor="composer-subject" className="w-14 shrink-0 text-xs leading-6 text-muted-foreground">{t('composer:field.subject')}</label>
          <input
            id="composer-subject"
            value={fields.subject}
            readOnly={editor.showRemovedInput}
            disabled={readOnly && !editor.showRemovedInput}
            autoComplete="off"
            maxLength={998}
            onChange={(event) => editor.update({ subject: event.target.value })}
            className="h-6 min-w-0 flex-1 bg-transparent text-[0.9375rem] font-medium outline-none disabled:cursor-not-allowed"
          />
          {(editor.kind === 'reply' || editor.kind === 'replyAll')
            && editor.sourceSubject !== null
            && normalizeThreadSubject(fields.subject) !== normalizeThreadSubject(editor.sourceSubject) && (
            <Tooltip>
              <TooltipTrigger
                type="button"
                data-slot="composer-thread-pill"
                aria-pressed={editor.threadDetached}
                disabled={readOnly}
                onClick={() => editor.setReplyThreadDetached(!editor.threadDetached)}
                className={cn(
                  'inline-flex shrink-0 cursor-pointer items-center rounded-full px-2 py-0.5 text-[11px] leading-4 font-medium transition-colors focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50',
                  editor.threadDetached
                    ? 'bg-blue-500/12 text-blue-600 hover:bg-blue-500/20 dark:bg-blue-400/15 dark:text-blue-400 dark:hover:bg-blue-400/25'
                    : 'bg-foreground/[0.06] text-muted-foreground hover:bg-foreground/[0.1] hover:text-foreground dark:bg-white/[0.08] dark:hover:bg-white/[0.14]',
                )}
              >
                {editor.threadDetached ? t('composer:thread.detach') : t('composer:thread.keep')}
              </TooltipTrigger>
              <TooltipContent>
                {editor.threadDetached ? t('composer:thread.detachHint') : t('composer:thread.keepHint')}
              </TooltipContent>
            </Tooltip>
          )}
        </div>
      </div>
      {showAutoSaveHint && (
        <div
          role="status"
          data-slot="auto-save-contacts-hint"
          className="mx-3 mb-1 flex shrink-0 animate-in flex-wrap items-center gap-x-1 gap-y-0.5 rounded-lg bg-muted/50 py-1 pr-1 pl-3 text-xs duration-150 fade-in-0 motion-reduce:animate-none"
        >
          <span className="mr-1">{t('composer:notice.autoSaveContactsPrompt')}</span>
          <span className="flex items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="hover:bg-muted"
              disabled={updateContactAutoSave.isPending}
              onClick={() => updateAutoSavePreference({ autoSaveContacts: true })}
            >
              {t('composer:notice.autoSaveContactsEnable')}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="hover:bg-muted"
              disabled={updateContactAutoSave.isPending}
              onClick={() => updateAutoSavePreference({ autoSaveContactsPromptDismissed: true })}
            >
              {t('composer:notice.autoSaveContactsDismiss')}
            </Button>
          </span>
        </div>
      )}
      <div className="contents" {...body.handlers}>
      {MailBodyEditor ? (
        <MailBodyEditor
          client={client}
          value={fields.bodyHtml}
          readOnly={readOnly}
          onChange={(bodyHtml) => editor.update({ bodyHtml })}
          editorRef={bodyRef}
          inlineImages={{ attachments: editor.attachments, loadPreview }}
          onInsertImage={insertPicked}
          onPasteClipboard={pasteClipboard}
          foldReplyQuote={foldsReplyQuote(editor.kind)}
          ai={{ client, draftId, kind: editor.kind, onAskAi, onOpenSettings: openAiSettings }}
        />
      ) : editorLoadFailed ? (
        <div role="alert" className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2">
          <p>{t('composer:editor.loadFailed')}</p>
          <Button type="button" variant="outline" onClick={retryEditor}>{t('composer:editor.reload')}</Button>
        </div>
      ) : (
        <div role="status" className="flex min-h-0 flex-1 items-center justify-center">{t('composer:editor.opening')}</div>
      )}
      </div>
      <AttachmentBar
        attachments={editor.attachments}
        policy={policy}
        readOnly={readOnly}
        busy={editor.attaching}
        onRemove={(id) => void runAttachment(() => removeAttachment(id))}
      />
      {/* Its own row above the bar, so the whole sentence fits and the bar's buttons never move (sending.md section 17.6). */}
      {reminder && (
        <div role="alert" data-slot={reminderKind.kind === 'attachment' ? 'attachment-reminder' : 'variable-reminder'}
          className="mx-3 flex shrink-0 animate-in flex-wrap items-center gap-x-1 gap-y-0.5 rounded-lg bg-muted/50 py-1 pr-1 pl-3 text-xs duration-150 fade-in-0 motion-reduce:animate-none">
          <span className="mr-1">
            {reminderKind.kind === 'attachment' ? t('composer:notice.attachmentMentioned') : t('composer:notice.pendingVariables', { count: reminderKind.count })}
          </span>
          <span className="flex items-center gap-1">
            {reminderKind.kind === 'attachment' ? (
              <Button type="button" variant="ghost" size="sm" className="hover:bg-muted" disabled={readOnly || busy || editor.attaching}
                onClick={() => void runAttachment(addAttachments)}>{t('composer:notice.addAttachment')}</Button>
            ) : (
              <Button type="button" variant="ghost" size="sm" className="hover:bg-muted" disabled={readOnly || busy}
                onClick={() => { setReminderAt(null); bodyRef.current?.focusPendingVariable() }}>{t('composer:notice.fillNow')}</Button>
            )}
            <Button type="button" variant="ghost" size="sm" className="hover:bg-muted" disabled={readOnly || busy}
              onClick={() => sendRef.current?.prepare(() => prepare({ skipAttachmentCheck: true, skipVariableCheck: reminderKind.kind === 'variables' }))}>{t('composer:notice.sendAnyway')}</Button>
          </span>
        </div>
      )}
      <OpenPgpMissingKeys openPgp={openPgp} />
      <SmimeMissingCertificates smime={smimeMenu} />
      <div className="flex shrink-0 flex-wrap items-center gap-1.5 px-4 py-3">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="h-8 gap-1.5 px-2.5 text-sm font-normal text-muted-foreground hover:text-foreground"
          disabled={!canAttach}
          aria-label={t('composer:attachment.add')}
          onClick={() => void attach()}
        >
          <HugeiconsIcon icon={Attachment01Icon} className="size-4 shrink-0" aria-hidden="true" />
          <span>{t('composer:attachment.button')}</span>
        </Button>
        <TemplateMenu
          client={client}
          draftId={draftId}
          editor={editor}
          disabled={!canAttach}
          run={runAttachment}
          onManage={openManageSignatures}
        />
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className={cn(
                  'h-8 max-w-44 gap-1.5 px-2.5 text-sm font-normal',
                  activeSignature ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                )}
                disabled={!canAttach}
                aria-label={activeSignature ? t('composer:signature.current', { name: activeSignature.name }) : t('composer:signature.choose')}
                title={activeSignature ? t('composer:signature.current', { name: activeSignature.name }) : t('composer:signature.choose')}
              />
            }
          >
            <HugeiconsIcon icon={QuillWrite01Icon} className="size-4 shrink-0" aria-hidden="true" />
            <span className="truncate">{activeSignature ? activeSignature.name : t('composer:signature.button')}</span>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" side="top" className="min-w-44">
            {(signaturesState?.signatures ?? []).map((sig) => (
              <DropdownMenuItem key={sig.id} onClick={() => pickSignature(sig.id)}>
                <span className="flex-1 truncate">{sig.name}</span>
                {activeSignatureId === sig.id && <HugeiconsIcon icon={Tick02Icon} className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />}
              </DropdownMenuItem>
            ))}
            {(signaturesState?.signatures.length ?? 0) > 0 && (
              <DropdownMenuItem onClick={() => pickSignature(null)}>
                <span className="flex-1 truncate">{t('composer:signature.none')}</span>
                {!activeSignatureBlock && <HugeiconsIcon icon={Tick02Icon} className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />}
              </DropdownMenuItem>
            )}
            {(signaturesState?.signatures.length ?? 0) > 0 && <DropdownMenuSeparator />}
            <DropdownMenuItem onClick={openManageSignatures}>
              {t('composer:signature.manage')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <ScheduleSendMenu
          value={scheduledAt}
          weekStartsOn={weekStartsOn}
          disabled={!canAttach}
          onChange={(next) => { setScheduledAt(next); setError(null) }}
        />

        <WatchReplyMenu
          value={watchReplyAt}
          baseDate={scheduledAt}
          weekStartsOn={weekStartsOn}
          disabled={!canAttach}
          onChange={(next) => { setWatchReplyAt(next); setError(null) }}
        />
        <OpenPgpSendMenu openPgp={openPgpMenu} disabled={!canAttach} />
        <SmimeSendMenu smime={smimeMenu} disabled={!canAttach} />
        {web ? (
          <div className="flex min-w-0 flex-auto flex-wrap items-center justify-end gap-1.5">{draftActions}</div>
        ) : draftActions}
      </div>
      </div>
      {contactsOpen && (
        <FailureBoundary area="contactCard" onFailure={report} resetKey={draftId}>
          <ComposerContactsSidebar
            client={client}
            mode={contactsMode}
            hiddenWhileDragging={activeSidebarDrag !== null}
            readOnly={readOnly}
            targetRow={targetRow}
            onTargetRowChange={handleTargetRowChange}
            rowByAddress={rowByAddress}
            ownAddresses={ownAddresses}
            onToggleRecipient={(person) => applySidebarSingleRecipient(person, targetRow, true)}
            onAddGroup={(members) => applySidebarGroupRecipients(members, targetRow)}
            onClose={closeContactsSidebar}
          />
        </FailureBoundary>
      )}
      <DragOverlay dropAnimation={null}>
        {(source) => {
          const data = source?.data as RecipientDragData | SidebarContactDragData | undefined
          if (!data) return null
          if ('kind' in data) {
            return data.kind === 'sidebar-recipients' ? <SidebarContactDragPreview data={data} /> : null
          }
          const chip = fields[data.row]?.[data.index]
          if (!chip) return null
          return (
            <span
              data-slot="recipient-chip-drag-preview"
              className={cn(
                'pointer-events-none inline-flex h-5 max-w-60 items-center truncate rounded-md px-2 text-xs shadow-md select-none',
                chip.valid ? 'bg-secondary text-secondary-foreground' : 'bg-destructive/10 text-destructive ring-1 ring-destructive/60 ring-inset',
              )}
            >
              {chip.valid ? chip.name || chip.address : chip.address}
            </span>
          )
        }}
      </DragOverlay>
      </DragDropProvider>
      <FileDropOverlay preview={dropPreview} />
      {web && <AlertDialog open={confirmReload} onOpenChange={(open) => { if (!open) setReloadToken(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:draft.reloadTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('composer:draft.reloadDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:action.continueEditing')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={!confirmReload} onClick={() => void reloadConflict()}>{t('composer:action.reload')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>}
      <AlertDialog open={confirmDiscard} onOpenChange={(open) => setDiscardToken(open ? editor.changeToken : null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:draft.discardTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{web ? t('composer:draft.deleteFromServer') : t('composer:draft.deleteDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:action.continueEditing')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={!confirmDiscard} onClick={() => void discard()}>{t('composer:action.discard')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  )
}

// A click stays a click: chips start moving after a few pixels (touch after a short hold).
const dragActivation = (event: PointerEvent) => event.pointerType === 'touch'
  ? [new PointerActivationConstraints.Delay({ value: 250, tolerance: 5 })]
  : [new PointerActivationConstraints.Distance({ value: 4 })]

// Shift or Cmd/Ctrl on a recipient chip belongs to selecting several chips (RecipientField), never to a chip move.
function preventChipDrag(event: PointerEvent, source: Draggable) {
  const data = source.data as RecipientDragData | SidebarContactDragData | undefined
  return !!data && !('kind' in data) && !event.altKey && (event.shiftKey || event.metaKey || (!IS_MAC && event.ctrlKey))
}

function formatRecipientGroup(list: Recipient[]) {
  const names = list.slice(0, 2).map((item) => item.name || item.address).join(t('composer:header.separator'))
  return list.length > 2 ? t('composer:header.more', { names, total: list.length }) : names
}

/** Summarizes To first and appends explicit Cc/Bcc counts when present. */
function summaryRecipients(fields: { to: Recipient[]; cc: Recipient[]; bcc: Recipient[] }) {
  const parts: string[] = []
  if (fields.to.length > 0) {
    parts.push(formatRecipientGroup(fields.to))
    if (fields.cc.length > 0) parts.push(t('composer:header.ccCount', { count: fields.cc.length }))
    if (fields.bcc.length > 0) parts.push(t('composer:header.bccCount', { count: fields.bcc.length }))
  } else if (fields.cc.length > 0) {
    parts.push(`${t('composer:field.cc')} ${formatRecipientGroup(fields.cc)}`)
    if (fields.bcc.length > 0) parts.push(t('composer:header.bccCount', { count: fields.bcc.length }))
  } else if (fields.bcc.length > 0) {
    parts.push(`${t('composer:field.bcc')} ${formatRecipientGroup(fields.bcc)}`)
  }
  return parts.join(' · ')
}

function headerSummary(accountName: string, recipientsSummary: string) {
  return `${accountName} → ${recipientsSummary}`
}
