/** Test instrumentation: counts Workbench function invocations (workbench-sync-renders.test.tsx). */
export const workbenchRenderStats = { renders: 0 }

export function noteWorkbenchRender() {
  workbenchRenderStats.renders += 1
}

/** Test instrumentation: counts MailSidebar function invocations. */
export const sidebarRenderStats = { renders: 0 }

export function noteSidebarRender() {
  sidebarRenderStats.renders += 1
}
