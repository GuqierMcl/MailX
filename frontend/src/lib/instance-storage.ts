let activeInstanceId: string | null = null

/** Only the authenticated Web host supplies an instance for this window. */
export function setStorageInstance(instanceId: string | null) {
  activeInstanceId = instanceId
}

/** Capture the key before asynchronous work that may outlive its workbench. */
export function instanceStorageKey(key: string, instanceId = activeInstanceId): string {
  return instanceId ? `${key}.instance.${instanceId}` : key
}
