import { instanceRpc, type LocalProof, type SecretOp } from './auth-api'

export type NotificationSource = { accountId: string; mailboxSourceId: string }
export type NotificationTemplate = { title: string; text: string }
export type NotificationDestination =
  | { kind: 'webhook'; url: SecretOp; token: SecretOp }
  | { kind: 'feishu'; url: SecretOp; signingKey: SecretOp }
  | { kind: 'wecom'; url: SecretOp }
  | { kind: 'telegram'; chatId: SecretOp; token: SecretOp }
  | { kind: 'bark'; url: SecretOp; deviceKey: SecretOp }
  | { kind: 'ntfy'; url: SecretOp; topic: SecretOp; token: SecretOp }

export type NotificationKind = NotificationDestination['kind']

type Version = { id: string; revision: number }
type Content = { name: string; sources: NotificationSource[] }

export type NotificationTarget = Version & Content & {
  template: NotificationTemplate | null
  // A paused row can retain a channel name from another server version.
  destination: { kind: string; origin: string; tokenSet?: boolean; signingKeySet?: boolean }
  state: 'disabled' | 'enabled' | 'paused'
  pauseReason: string | null
  lastResult: string | null
  dropped: number
}

export type NotificationUpdate =
  | { command: 'instance_save_notification_target'; input: Partial<Version> & Content & {
    template: NotificationTemplate; destination: NotificationDestination; confirmHttp: boolean; proof: LocalProof
  } }
  | { command: 'instance_disable_notification_target'; input: Version }
  | { command: 'instance_test_notification_target' | 'instance_enable_notification_target'
      | 'instance_reconfirm_notification_target' | 'instance_delete_notification_target'; input: Version & { proof: LocalProof } }

export type NotificationRequest = NotificationUpdate | { command: 'instance_list_notification_targets'; input: Record<string, never> }

export function listNotificationTargets(token: string, signal: AbortSignal) {
  return instanceRpc<{ targets: NotificationTarget[]; available: boolean }>(token, {
    command: 'instance_list_notification_targets', input: {},
  }, signal)
}

// A lost reply can mean a test already went out or a change already took effect.
export function updateNotificationTarget(token: string, request: NotificationUpdate) {
  if (request.command === 'instance_test_notification_target') {
    return instanceRpc<{ result: string }>(token, request, undefined, data => typeof data?.result === 'string')
  }
  return instanceRpc<Version>(token, request, undefined, data => !!data?.id &&
    (!request.input.id || data.id === request.input.id) && Number.isSafeInteger(data.revision))
}
