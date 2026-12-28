let activeInstanceId: string | null = null
const BOOT_INSTANCE = 'mailx.boot.instance'

/** A tab-local hint for first paint only. Authentication selects the actual storage keys. */
export function bootInstanceId(): string | undefined {
  try {
    const value = sessionStorage.getItem(BOOT_INSTANCE)
    return value && /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(value) ? value : undefined
  } catch {
    return undefined
  }
}

/** Only the authenticated Web host supplies an instance for this window. */
export function setStorageInstance(instanceId: string | null) {
  activeInstanceId = instanceId
  try {
    if (instanceId) sessionStorage.setItem(BOOT_INSTANCE, instanceId)
    else sessionStorage.removeItem(BOOT_INSTANCE)
  } catch { /* The active instance is always available in memory. */ }
}

/** Capture the key before asynchronous work that may outlive its workbench. */
export function instanceStorageKey(key: string, instanceId = activeInstanceId): string {
  return instanceId ? `${key}.instance.${instanceId}` : key
}
