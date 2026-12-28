export const editCommands = ['undo', 'redo', 'cut', 'copy', 'paste', 'selectAll'] as const
export type EditCommand = typeof editCommands[number]

export const definitions = {
  mailx: ['about', 'update', 'settings', 'accounts', 'quit'],
  file: ['compose', 'attach', 'print', 'close'],
  edit: [...editCommands, 'search'],
  view: ['toggleSidebar', 'toggleReader', 'toggleAssistant', 'appearance', 'toggleFullscreen'],
  message: ['refresh', 'reply', 'replyAll', 'forward', 'toggleRead', 'toggleStar', 'archive', 'delete', 'send'],
  window: ['minimize', 'maximize', 'mainWindow', 'openWindows'],
  help: ['guide', 'shortcuts'],
} as const

export const themes = ['themeSystem', 'themeLight', 'themeDark'] as const
export type GroupId = keyof typeof definitions
export type ProfileCommandId = `switchProfile:${string}`
export type BuiltInCommandId = Exclude<typeof definitions[GroupId][number], 'appearance' | 'openWindows'> | typeof themes[number] | 'signatures' | 'aiSettings'
export type CommandId = BuiltInCommandId | ProfileCommandId

export function isProfileCommand(id: string): id is ProfileCommandId {
  return id.startsWith('switchProfile:')
}

export const accelerators: Partial<Record<CommandId, string>> = {
  settings: 'CmdOrCtrl+Comma',
  quit: 'CmdOrCtrl+Q',
  compose: 'CmdOrCtrl+N',
  print: 'CmdOrCtrl+P',
  close: 'CmdOrCtrl+W',
  undo: 'CmdOrCtrl+Z',
  redo: 'CmdOrCtrl+Shift+Z',
  cut: 'CmdOrCtrl+X',
  copy: 'CmdOrCtrl+C',
  paste: 'CmdOrCtrl+V',
  selectAll: 'CmdOrCtrl+A',
  search: 'CmdOrCtrl+F',
  toggleSidebar: 'CmdOrCtrl+B',
  toggleAssistant: 'CmdOrCtrl+J',
  send: 'CmdOrCtrl+Enter',
  minimize: 'CmdOrCtrl+M',
}

export type MenuItem = {
  id: string
  label: string
  enabled: boolean
  checked?: boolean
  accelerator?: string
  items?: MenuItem[]
  separatorBefore?: boolean
  native?: boolean
}

export type MenuGroup = { id: GroupId; label: string; items: MenuItem[] }
