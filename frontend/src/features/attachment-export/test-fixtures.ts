import type { Job, Item } from './history'

export const savedJob: Job = {
  id: 'j', created: 1000, name: 'invoice.pdf', path: 'A', attachments: 1, folders: 1,
  total: 1, done: 1, failed: 0, cancelled: 0, cancelling: 0, shelved: 0, fallback: 0,
  running: 0, waiting: 0, unverified: 0, cancellable: 0, error: null,
  hidden: false, migration: false, pending: false,
}
export const savedItem: Item = {
  id: 1, name: 'invoice.pdf', originalName: 'invoice.pdf', base: 'invoice.pdf', path: 'A', folder: 'a',
  attachment: 'one', status: 'done', error: null, kind: 'copy', oldPath: null, oldName: null,
  location: 1, canShelve: false, cancellable: false, unverified: false,
}
