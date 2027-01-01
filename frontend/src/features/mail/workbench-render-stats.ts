/** Test instrumentation: counts Workbench function invocations (workbench-sync-renders.test.tsx). */
export const workbenchRenderStats = { renders: 0 }

export function noteWorkbenchRender() {
  workbenchRenderStats.renders += 1
}
