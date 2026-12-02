import type { DraftKind, TemplatesState } from '@/generated/accounts'

/** Kinds with a global default; reply-all follows reply. */
export const GLOBAL_TEMPLATE_KINDS = ['new', 'reply', 'forward'] as const satisfies readonly DraftKind[]
export const ALL_TEMPLATE_KINDS = ['new', 'reply', 'replyAll', 'forward'] as const satisfies readonly DraftKind[]

/**
 * The template `accountId` starts `kind` with: its own override, else (for reply-all) whatever it uses for reply,
 * else the global default. Mirrors `TemplatesState::effective_template_id` in the core.
 */
export function effectiveTemplateId(state: TemplatesState, accountId: string, kind: DraftKind): string | null {
  const own = state.accountDefaults.find((item) => item.accountId === accountId && item.kind === kind)?.selection
  if (own?.mode === 'none') return null
  if (own?.mode === 'specific') return own.templateId
  if (kind === 'replyAll') return effectiveTemplateId(state, accountId, 'reply')
  return state.defaults.find((item) => item.kind === kind)?.templateId ?? null
}
