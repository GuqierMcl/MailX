import type {
  DraftKind,
  GlobalReplySignatureMode,
  SenderIdentity,
  SignaturesState,
} from '@/generated/accounts'

/** Returns the global default signature ID for new mail, or null when unset. */
export function resolveGlobalNewSignatureId(state: SignaturesState): string | null {
  return state.signatures.find((sig) => sig.isDefault)?.id ?? null
}

/** Returns the global default signature ID for replies and forwards, or null when suppressed/unset. */
export function resolveGlobalReplySignatureId(state: SignaturesState): string | null {
  const mode: GlobalReplySignatureMode = state.replyDefault ?? { mode: 'followNew' }
  if (mode.mode === 'none') return null
  if (mode.mode === 'specific') return mode.signatureId
  return resolveGlobalNewSignatureId(state)
}

/**
 * Resolves the effective signature ID for an account + optional alias + draft kind,
 * mirroring `AccountService::sender_signature_id` in `core/src/accounts/identities.rs`.
 */
export function resolveEffectiveSignatureId(
  state: SignaturesState,
  accountId: string,
  kind: DraftKind,
  alias?: SenderIdentity | null,
): string | null {
  const globalNewId = resolveGlobalNewSignatureId(state)
  const globalReplyId = resolveGlobalReplySignatureId(state)

  const acctNewOverride = state.accountDefaults.find((item) => item.accountId === accountId)?.selection
  const hasAcctNewOverride = Boolean(acctNewOverride && acctNewOverride.mode !== 'followDefault')
  const acctNewId = !acctNewOverride || acctNewOverride.mode === 'followDefault'
    ? globalNewId
    : acctNewOverride.mode === 'none'
      ? null
      : acctNewOverride.signatureId

  const acctReplyOverride = (state.accountReplyDefaults ?? []).find((item) => item.accountId === accountId)?.selection
  const resolveAccountReply = (): string | null => {
    if (!acctReplyOverride || acctReplyOverride.mode === 'auto') {
      return hasAcctNewOverride ? acctNewId : globalReplyId
    }
    if (acctReplyOverride.mode === 'none') return null
    if (acctReplyOverride.mode === 'specific') return acctReplyOverride.signatureId
    if (acctReplyOverride.mode === 'followGlobal') return globalReplyId
    return acctNewId
  }

  const acctReplyId = resolveAccountReply()
  if (!alias || alias.isPrimary) {
    return kind === 'new' ? acctNewId : acctReplyId
  }

  const aliasNewId = alias.signature.mode === 'none'
    ? null
    : alias.signature.mode === 'specific'
      ? alias.signature.signatureId
      : acctNewId
  if (kind === 'new') return aliasNewId

  const replySig = alias.replySignature ?? { mode: 'auto' }
  if (replySig.mode === 'none') return null
  if (replySig.mode === 'specific') return replySig.signatureId
  if (replySig.mode === 'sameAsNew') return aliasNewId
  if (replySig.mode === 'followAccount') return acctReplyId
  return alias.signature.mode !== 'followAccount' ? aliasNewId : acctReplyId
}
