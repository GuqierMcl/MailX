import type { DraftKind, SenderIdentity, TemplatesState } from '@/generated/accounts'

/** Kinds with a global default; reply-all follows reply. */
export const GLOBAL_TEMPLATE_KINDS = ['new', 'reply', 'forward'] as const satisfies readonly DraftKind[]
export const ALL_TEMPLATE_KINDS = ['new', 'reply', 'replyAll', 'forward'] as const satisfies readonly DraftKind[]

/**
 * The template an address starts `kind` with: the address's own override, else (for reply-all) its reply override,
 * else the account's (account override, then the global default). Mirrors `identity_template_id` in the core.
 */
export function effectiveTemplateId(
  state: TemplatesState,
  accountId: string,
  kind: DraftKind,
  identity?: Pick<SenderIdentity, 'template'> | null,
): string | null {
  if (identity) {
    const own = (k: DraftKind) => identity.template?.find((item) => item.kind === k)?.selection
    const selection = own(kind) ?? (kind === 'replyAll' ? own('reply') : undefined)
    if (selection?.mode === 'none') return null
    if (selection?.mode === 'specific') return selection.templateId
  }
  const own = state.accountDefaults.find((item) => item.accountId === accountId && item.kind === kind)?.selection
  if (own?.mode === 'none') return null
  if (own?.mode === 'specific') return own.templateId
  if (kind === 'replyAll') return effectiveTemplateId(state, accountId, 'reply')
  return state.defaults.find((item) => item.kind === kind)?.templateId ?? null
}
