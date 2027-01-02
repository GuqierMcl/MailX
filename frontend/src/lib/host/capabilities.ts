import { currentHost, isMac, mockTransport, onDesktopShell, os } from './env'

/**
 * What the current shell can do, independent of which backend answers.
 * `partial` means the action is offered but cannot confirm its outcome.
 */
export type Capability =
  | 'windowChrome'
  | 'windowTranslucency'
  | 'linuxGraphicsCompatibility'
  | 'nativeMenu'
  | 'appLifecycle'
  | 'tray'
  | 'backgroundRun'
  | 'unreadBadge'
  | 'trayFlash'
  | 'autostart'
  | 'defaultMailClient'
  | 'systemNotification'
  | 'nativeSaveDialog'
  | 'revealInFileManager'
  | 'downloadDirectory'
  | 'osDragDrop'
  | 'osClipboardFiles'
  | 'dispatchCopyVerificationCode'
  | 'inAppUpdate'
  | 'mailBackups'
  | 'localFolders'
  | 'nativeMcpAgentSetup'
  | 'githubCliAuth'
  | 'diagnosticLogs'
  | 'customOAuthClient'
  | 'storageLocation'
  | 'printMail'

export type CapabilityState = 'full' | 'partial' | 'none'

/**
 * The desktop host answers most of these at runtime (`LifecycleSnapshot`,
 * `AutostartSnapshot`); this table only states what the shell can ever offer.
 */
const DESKTOP: Record<Capability, CapabilityState> = {
  windowChrome: 'full',
  windowTranslucency: onDesktopShell() && isMac ? 'full' : 'none',
  linuxGraphicsCompatibility: os === 'linux' ? 'full' : 'none',
  nativeMenu: 'full',
  appLifecycle: 'full',
  tray: 'full',
  backgroundRun: 'full',
  unreadBadge: 'full',
  trayFlash: 'partial',
  autostart: 'full',
  defaultMailClient: 'full',
  systemNotification: 'full',
  nativeSaveDialog: 'full',
  revealInFileManager: 'full',
  downloadDirectory: 'full',
  osDragDrop: 'full',
  osClipboardFiles: 'full',
  dispatchCopyVerificationCode: 'full',
  inAppUpdate: 'full',
  localFolders: 'full',
  mailBackups: 'none',
  nativeMcpAgentSetup: 'full',
  githubCliAuth: 'full',
  diagnosticLogs: 'full',
  customOAuthClient: 'full',
  storageLocation: 'full',
  printMail: 'full',
}

/** A browser has no shell to talk to; only what a page can do itself remains. */
const BROWSER: Record<Capability, CapabilityState> = {
  windowChrome: 'none',
  windowTranslucency: 'none',
  linuxGraphicsCompatibility: 'none',
  nativeMenu: 'none',
  appLifecycle: 'none',
  tray: 'none',
  backgroundRun: 'none',
  unreadBadge: 'none',
  trayFlash: 'none',
  autostart: 'none',
  defaultMailClient: 'none',
  systemNotification: 'none',
  nativeSaveDialog: 'none',
  revealInFileManager: 'none',
  downloadDirectory: 'none',
  osDragDrop: 'none',
  osClipboardFiles: 'none',
  dispatchCopyVerificationCode: 'partial',
  inAppUpdate: 'none',
  localFolders: 'full',
  mailBackups: 'full',
  nativeMcpAgentSetup: 'none',
  githubCliAuth: 'none',
  diagnosticLogs: 'none',
  customOAuthClient: 'none',
  storageLocation: 'none',
  printMail: 'full',
}

/**
 * A development browser on synthetic data stands in for the desktop core: that
 * is how the desktop-only settings are previewed without the Tauri host. A
 * build talking to `mailx-server` offers none of it, and neither does a
 * packaged desktop app running without the host.
 */
function table(): Record<Capability, CapabilityState> {
  return currentHost() === 'desktop' || mockTransport ? DESKTOP : BROWSER
}

export const capabilities: Record<Capability, CapabilityState> = table()

/** Whether this shell offers the capability at all. */
export function supports(capability: Capability): boolean {
  return table()[capability] !== 'none'
}
