import { instanceRpc, type LocalProof } from './auth-api'
import type { NotificationSource } from './notification-api'

export type PushIdentity = { publicKey: string; keyVersion: string }
export const verificationModes = ['off', 'hint', 'code'] as const
export type VerificationMode = typeof verificationModes[number]
export type PushSource = NotificationSource & {
  verificationHint: boolean
  verificationMode: VerificationMode
  verificationGrant?: VerificationMode
}
type Version = { id: string; revision: number }
export type PushBinding = Version & { origin: string; deviceLabel?: string; expiresAt: number; sources: PushSource[] }
export type CurrentBinding = PushBinding & { endpointHash: string }
export type PushStatus = {
  available: boolean
  identity: PushIdentity | null
  current: CurrentBinding | null
  others: PushBinding[]
}

type RegisterInput = Partial<Version> & {
  proof: LocalProof
  keyVersion: string
  sources: NotificationSource[]
  subscription: { endpoint: string; p256dh: string; auth: string }
  expirationTime: number | null
}

type ModeInput = Version & { sources: NotificationSource[]; mode: VerificationMode }
type LocalModeInput = ModeInput & { endpointHash: string; proof?: LocalProof; revoke?: boolean; workerVersion?: 2 }

export type WebPushRequest =
  | { command: 'instance_get_web_push' | 'instance_prepare_web_push'; input: Record<string, never> }
  | { command: 'instance_register_web_push'; input: RegisterInput }
  | { command: 'instance_test_web_push'; input: Version & { proof: LocalProof } }
  | { command: 'instance_revoke_web_push'; input: Version }
  | { command: 'instance_set_web_push_verification_mode'; input: LocalModeInput }
  | { command: 'instance_reduce_web_push_verification_mode'; input: ModeInput }
  | { command: 'instance_ack_web_push_focus' | 'instance_claim_web_notice' | 'instance_resolve_web_push_click' | 'instance_prepare_web_push_copy'; input: { displayId: string } }
  | { command: 'instance_complete_web_push_copy'; input: { displayId: string; recognitionId: string } }

function validBinding(binding: PushBinding | undefined, local: boolean) {
  return !!binding?.id && Number.isSafeInteger(binding.revision) && Array.isArray(binding.sources) &&
    binding.sources.every(source => source?.accountId && source.mailboxSourceId &&
      verificationModes.includes(source.verificationMode) &&
      (!local || (source.verificationGrant && verificationModes.includes(source.verificationGrant))))
}

// Registration and mode changes share only mailbox identities, never the server's grants.
function identities(sources: NotificationSource[]) {
  return sources.map(({ accountId, mailboxSourceId }) => ({ accountId, mailboxSourceId }))
}

export async function getWebPush(token: string, signal?: AbortSignal) {
  const data = await instanceRpc<PushStatus>(token, { command: 'instance_get_web_push', input: {} }, signal)
  if (typeof data?.available !== 'boolean' || !Array.isArray(data.others) ||
      !data.others.every(binding => validBinding(binding, false)) ||
      (data.current !== null && (!data.current?.endpointHash || !validBinding(data.current, true)))) {
    throw new Error('Invalid Web Push status')
  }
  return data
}

export function prepareWebPush(token: string) {
  return instanceRpc<PushIdentity>(token, { command: 'instance_prepare_web_push', input: {} }, undefined,
    data => !!data?.publicKey && !!data.keyVersion)
}

export function registerWebPush(token: string, input: RegisterInput) {
  return instanceRpc<CurrentBinding>(token, { command: 'instance_register_web_push', input: { ...input, sources: identities(input.sources) } }, undefined,
    data => !!data?.id && !!data.endpointHash && Number.isSafeInteger(data.revision))
}

export function setWebPushVerification(token: string, input: LocalModeInput) {
  return instanceRpc<CurrentBinding>(token, {
    command: 'instance_set_web_push_verification_mode', input: { ...input, sources: identities(input.sources) },
  }, undefined, data => data?.id === input.id && data.endpointHash === input.endpointHash && validBinding(data, true))
}

export function reduceWebPushVerification(token: string, { id, revision }: Version, sources: NotificationSource[], mode: 'off' | 'hint') {
  return instanceRpc<PushBinding>(token, {
    command: 'instance_reduce_web_push_verification_mode', input: { id, revision, sources: identities(sources), mode },
  }, undefined, data => data?.id === id && validBinding(data, false))
}

export function testWebPush(token: string, { id, revision }: Version, proof: LocalProof) {
  return instanceRpc<{ result: string }>(token, { command: 'instance_test_web_push', input: { id, revision, proof } },
    undefined, data => typeof data?.result === 'string')
}

export function revokeWebPush(token: string, { id, revision }: Version) {
  return instanceRpc<object>(token, { command: 'instance_revoke_web_push', input: { id, revision } }, undefined,
    data => !!data && typeof data === 'object')
}
