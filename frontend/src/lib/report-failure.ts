import type { UiArea } from '@/generated/accounts'

/** A reporter for `FailureBoundary` that never throws or waits. */
export function reportFailureTo(client: { reportUiFailure(area: UiArea): Promise<void> }) {
  return (area: UiArea) => { void client.reportUiFailure(area).catch(() => undefined) }
}
