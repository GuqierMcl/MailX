import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon } from '@hugeicons/core-free-icons'
import type { Folder } from '@/generated/accounts'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Command, CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { buildFolderTree, type FolderNode } from './folder-tree'
import { FolderNameDialog } from './folder-dialogs'
import { folderLabel } from './mailbox'
import { ROLE_ICONS } from './sidebar-shared'
import { loadRecentTargets, moveTargets, type MoveAbility, type MoveRequest } from './use-move-email'

type MoveToFolderDialogProps = {
  request: MoveRequest | null
  folders: Folder[]
  /** Where the messages' account can file mail; see `accountMoveAbility`. */
  ability: MoveAbility
  onPick: (folder: Folder) => void
  onCancel: () => void
  /** Creates a new folder for the messages' account and picks it immediately. */
  onCreateFolder?: (name: string) => Promise<Folder>
  /** Gmail accounts: hide the `[Gmail]` namespace container and list its children at the root. */
  flattenGmailNamespace?: boolean
}

/** The folder tree in display order, each with its depth; containers that cannot take mail stay as headings. */
function flatten(nodes: FolderNode[], depth = 0): { folder: Folder; depth: number }[] {
  return nodes.flatMap((node) => [{ folder: node.folder, depth }, ...flatten(node.children, depth + 1)])
}

/** What the empty list says when the account has nowhere to file the mail. */
function emptyTargetsText(ability: MoveAbility): string {
  if (ability === 'local') return t('mail:moveToNoLocalFolder')
  if (ability === 'none') return t('mail:moveToUnsupported')
  return t('mail:moveToNoServerFolder')
}

/**
 * Picks the folder to move messages to: the account's recently used targets
 * first, then its whole folder tree. Type to filter, arrows to choose, Enter to
 * move, Esc to close. See `useMoveEmail`.
 */
export function MoveToFolderDialog({ request, folders, ability, onPick, onCancel, onCreateFolder, flattenGmailNamespace = false }: MoveToFolderDialogProps) {
  useTranslation()
  const [creating, setCreating] = useState(false)
  const items = request?.items.filter((item) => !item.localOnly) ?? []
  const accountId = items[0]?.accountId ?? ''
  const accountFolders = folders.filter((folder) => folder.accountId === accountId)
  const targets = new Set(moveTargets(folders, accountId, items, ability).map((folder) => folder.id))
  const recent = request ? loadRecentTargets(accountId).flatMap((id) => {
    const folder = accountFolders.find((item) => item.id === id)
    return folder && targets.has(id) ? [folder] : []
  }) : []
  const tree = flatten(buildFolderTree(accountFolders, { flattenGmailNamespace }))
    // A container with nothing movable below it is noise.
    .filter(({ folder }) => targets.has(folder.id) || accountFolders.some((child) => child.parentId === folder.id))
  const row = (folder: Folder, depth: number, prefix: string) => (
    <CommandItem
      key={`${prefix}:${folder.id}`}
      value={`${prefix}:${folder.id}`}
      keywords={[folderLabel(folder), folder.name]}
      disabled={!targets.has(folder.id)}
      onSelect={() => onPick(folder)}
    >
      <span style={{ width: depth * 16 }} className="shrink-0" aria-hidden />
      <HugeiconsIcon icon={ROLE_ICONS[folder.role]} strokeWidth={2} className="text-muted-foreground" />
      <span className="truncate">{folderLabel(folder)}</span>
    </CommandItem>
  )
  return (
    <>
      <CommandDialog
        open={request !== null && !creating}
        onOpenChange={(open) => { if (!open && !creating) onCancel() }}
        title={t('mail:moveToTitle', { count: items.length })}
        description={t('mail:moveToDescription')}
        className="sm:max-w-md"
      >
        {/* Match folder names only, never the internal ids in item values. */}
        <Command loop filter={(_value, search, keywords) => {
          const query = search.trim().toLowerCase()
          return !query || keywords?.some((keyword) => keyword.toLowerCase().includes(query)) ? 1 : 0
        }}>
          <CommandInput placeholder={t('mail:moveToSearch')} />
          <CommandList>
            <CommandEmpty>{targets.size === 0 ? emptyTargetsText(ability) : t('mail:moveToNoFolder')}</CommandEmpty>
            {recent.length > 0 && (
              <CommandGroup heading={t('mail:moveToRecent')}>
                {recent.map((folder) => row(folder, 0, 'recent'))}
              </CommandGroup>
            )}
            <CommandGroup heading={t('mail:moveToAll')}>
              {tree.map(({ folder, depth }) => row(folder, depth, 'all'))}
            </CommandGroup>
          </CommandList>
          {onCreateFolder && (
            <div className="flex items-center border-t border-border/60 p-1.5">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="w-full justify-start gap-2 font-normal"
                onClick={() => setCreating(true)}
              >
                <HugeiconsIcon icon={Add01Icon} strokeWidth={2} className="size-4 text-muted-foreground" />
                <span>{t('mail:moveToNewFolder')}</span>
              </Button>
            </div>
          )}
        </Command>
      </CommandDialog>
      {creating && onCreateFolder && (
        <FolderNameDialog
          open
          title={t('mail:folderCreateTitle')}
          submitLabel={t('mail:folderCreateSubmit')}
          onClose={() => setCreating(false)}
          onSubmit={async (name) => {
            const created = await onCreateFolder(name)
            setCreating(false)
            onPick(created)
          }}
        />
      )}
    </>
  )
}
