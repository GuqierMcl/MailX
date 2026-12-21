import { useCallback, useEffect, useRef } from 'react'
import type { DraftKind, SenderIdentity, TemplateVariable, TemplatesState } from '@/generated/accounts'
import { effectiveTemplateId } from '@/features/settings/template-defaults'
import { resolveSenderIdentity } from '@/lib/sender-identities'
import { toMailAddresses } from './address-parse'
import { pendingVariableCount } from './template-variables'
import { AUTOSAVE_DELAY_MS, type DraftEditor } from './use-draft-editor'

/**
 * Recipient changes settle this long (they are often added a few at once) before the template follows them. A new
 * sender is one pick, so it is followed at once.
 */
export const TEMPLATE_FOLLOW_DELAY_MS = AUTOSAVE_DELAY_MS

const SENDER_VARIABLES: readonly TemplateVariable[] = ['myName', 'myEmail']
const RECIPIENT_VARIABLES: readonly TemplateVariable[] = ['recipientName', 'recipientEmail']

type Changed = { sender: boolean; to: boolean }

/**
 * What an untouched draft should apply after its sender or To changed (sending.md section 17.10): `undefined` for
 * nothing, `null` to clear the template, else a template id. A new sender brings its own default template; the same
 * template is applied again when the change alters values it shows (my name or address, recipients). Recipient
 * variables still waiting for a value are filled by the next save, so they need no new apply.
 */
export function templateToFollow(
  state: TemplatesState,
  draft: { accountId: string; kind: DraftKind; templateId: string | null; bodyHtml: string },
  changed: Changed,
  identity?: Pick<SenderIdentity, 'template'> | null,
): string | null | undefined {
  const next = changed.sender ? effectiveTemplateId(state, draft.accountId, draft.kind, identity) : draft.templateId
  const template = next ? state.templates.find((item) => item.id === next) : null
  // A default that points at a deleted template: leave the draft alone.
  if (template === undefined) return undefined
  if (next !== draft.templateId) return next
  if (!template) return undefined
  const uses = (keys: readonly TemplateVariable[]) => template.variables.some((key) => keys.includes(key))
  if (changed.sender && uses(SENDER_VARIABLES)) return next
  if (changed.to && uses(RECIPIENT_VARIABLES) && pendingVariableCount(draft.bodyHtml) === 0) return next
  return undefined
}

/**
 * Keeps an untouched draft's template in step with its sender and To recipients. Once the user has written anything
 * the draft is left alone; the template menu is still there to switch by hand.
 */
export function useTemplateFollow(
  editor: DraftEditor,
  templates: TemplatesState | undefined,
  enabled: boolean,
  identities?: readonly SenderIdentity[],
) {
  const fields = editor.fields
  const templateId = editor.templateStamp.templateId
  const senderKey = fields ? JSON.stringify([fields.accountId, fields.senderAddress?.toLowerCase() ?? null]) : null
  const toKey = fields ? JSON.stringify(toMailAddresses(fields.to).map((item) => [item.name ?? null, item.address.toLowerCase()])) : null

  const editorRef = useRef(editor)
  const templatesRef = useRef(templates)
  const enabledRef = useRef(enabled)
  const identitiesRef = useRef(identities)
  useEffect(() => {
    editorRef.current = editor
    templatesRef.current = templates
    enabledRef.current = enabled
    identitiesRef.current = identities
  })

  const seen = useRef<{ sender: string; to: string; templateId: string | null } | null>(null)
  const pending = useRef<Changed>({ sender: false, to: false })
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  useEffect(() => () => clearTimeout(timer.current), [])

  // The latest decision step, behind a ref so the timer and a retry always call the current one.
  const run = useRef(() => {})
  const schedule = useCallback(() => {
    clearTimeout(timer.current)
    timer.current = setTimeout(() => run.current(), pending.current.sender ? 0 : TEMPLATE_FOLLOW_DELAY_MS)
  }, [])
  useEffect(() => {
    run.current = () => {
      const changed = pending.current
      if (!changed.sender && !changed.to) return
      const current = editorRef.current
      const state = templatesRef.current
      // Without the template list yet, wait: its arrival schedules this again.
      if (!state) return
      pending.current = { sender: false, to: false }
      const fields = current.latest()
      if (!enabledRef.current || !fields || !current.isUntouched()) return
      const identity = identitiesRef.current
        ? resolveSenderIdentity(identitiesRef.current, fields.accountId, fields.senderAddress)
        : undefined
      const next = templateToFollow(state, {
        accountId: fields.accountId, kind: current.kind, templateId: current.templateStamp.templateId, bodyHtml: fields.bodyHtml,
      }, changed, identity)
      if (next === undefined) return
      current.followTemplate(next).then((result) => {
        if (result !== 'busy') return
        // Usually the signature switching with the sender: go as soon as it is done.
        pending.current = { sender: pending.current.sender || changed.sender, to: pending.current.to || changed.to }
        void current.idle().then(() => run.current())
      }, () => {
        // An automatic switch that fails leaves the draft as it was; the template menu still works.
      })
    }
  }, [])

  useEffect(() => {
    if (senderKey === null || toKey === null) return
    const before = seen.current
    seen.current = { sender: senderKey, to: toKey, templateId }
    if (!before) return
    const sender = before.sender !== senderKey
    // A `to` change arriving alongside a template switch came from the template's
    // own preset recipients (already filled by the core), not from user typing.
    const to = before.to !== toKey && before.templateId === templateId
    if (!sender && !to) return
    pending.current = { sender: pending.current.sender || sender, to: pending.current.to || to }
    schedule()
  }, [schedule, senderKey, templateId, toKey])

  // The template list arrived after a change was noticed.
  useEffect(() => {
    if (!templates || (!pending.current.sender && !pending.current.to)) return
    schedule()
  }, [schedule, templates])
}
