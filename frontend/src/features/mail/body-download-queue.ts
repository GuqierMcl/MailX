import { useEffect, useMemo } from 'react'
import type { MailxClient } from '@/lib/mailx-client'

export const MAX_CONCURRENT_BODY_DOWNLOADS_PER_ACCOUNT = 2

type QueueTask<T> = {
  accountId: string
  priority: number
  signal?: AbortSignal
  run: () => Promise<T>
  resolve: (value: T) => void
  reject: (reason?: unknown) => void
}

export type BodyDownloadQueue = {
  enqueue: <T>(input: {
    accountId: string
    priority?: number
    signal?: AbortSignal
    run: () => Promise<T>
  }) => Promise<T>
  cancelAccount: (accountId: string) => void
}

/**
 * Per-account concurrency-limited body fetch queue. Expanding many uncached
 * cards in a long conversation will not burst parallel IMAP/EWS body downloads.
 */
export function createBodyDownloadQueue(maxPerAccount = MAX_CONCURRENT_BODY_DOWNLOADS_PER_ACCOUNT): BodyDownloadQueue {
  const running = new Map<string, number>()
  const waiting: QueueTask<unknown>[] = []

  const pump = () => {
    for (let i = 0; i < waiting.length; ) {
      const task = waiting[i]
      if (task.signal?.aborted) {
        waiting.splice(i, 1)
        task.reject(new DOMException('Aborted', 'AbortError'))
        continue
      }
      const active = running.get(task.accountId) ?? 0
      if (active >= maxPerAccount) {
        i += 1
        continue
      }
      waiting.splice(i, 1)
      running.set(task.accountId, active + 1)
      void Promise.resolve()
        .then(() => {
          if (task.signal?.aborted) throw new DOMException('Aborted', 'AbortError')
          return task.run()
        })
        .then(task.resolve, task.reject)
        .finally(() => {
          const left = (running.get(task.accountId) ?? 1) - 1
          if (left <= 0) running.delete(task.accountId)
          else running.set(task.accountId, left)
          pump()
        })
    }
  }

  return {
    enqueue<T>({ accountId, priority = 0, signal, run }: {
      accountId: string
      priority?: number
      signal?: AbortSignal
      run: () => Promise<T>
    }): Promise<T> {
      if (signal?.aborted) {
        return Promise.reject(new DOMException('Aborted', 'AbortError'))
      }
      return new Promise<T>((resolve, reject) => {
        const entry: QueueTask<unknown> = {
          accountId,
          priority,
          signal,
          run,
          resolve: resolve as (value: unknown) => void,
          reject,
        }
        // Keep higher-priority (in-viewport / active) tasks ahead of offscreen ones.
        const insertAt = waiting.findIndex((item) => item.priority < priority)
        if (insertAt < 0) waiting.push(entry)
        else waiting.splice(insertAt, 0, entry)
        if (signal) {
          signal.addEventListener('abort', () => {
            const index = waiting.indexOf(entry)
            if (index >= 0) {
              waiting.splice(index, 1)
              reject(new DOMException('Aborted', 'AbortError'))
            }
          }, { once: true })
        }
        pump()
      })
    },
    cancelAccount(accountId: string) {
      for (let i = waiting.length - 1; i >= 0; i -= 1) {
        if (waiting[i].accountId !== accountId) continue
        const [removed] = waiting.splice(i, 1)
        removed.reject(new DOMException('Account removed', 'AbortError'))
      }
    },
  }
}

export function useBodyDownloadQueue(client: MailxClient): BodyDownloadQueue {
  const queue = useMemo(() => createBodyDownloadQueue(), [])
  useEffect(() => client.onAccountRemoved(({ accountId }) => {
    queue.cancelAccount(accountId)
  }), [client, queue])
  return queue
}
