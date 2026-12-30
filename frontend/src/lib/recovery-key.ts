/**
 * The text of the saved sync recovery key file.
 *
 * The phrase is the vault key in readable form, so the file says plainly what
 * it is and what happens if it leaks. Bilingual on purpose: the same file may be
 * opened on a machine set to either language.
 */
export const RECOVERY_KEY_FILE_NAME = 'MailX-sync-recovery-key.txt'

const LOWER_ALPHA_WORD = /^[a-z]+$/

function parseLineWords(line: string): string[] {
  const cleaned = line
    .replace(/(?:\(\d+\)|\b\d+\s*[.)、:：-])\s*/g, ' ')
    .replace(/[,，;；\t]+/g, ' ')
    .trim()
  if (!cleaned) return []
  return cleaned
    .split(/\s+/)
    .map((word) => word.trim().toLowerCase())
    .filter(Boolean)
}

/**
 * Extracts recovery-key words from plain text, numbered lists (`1. word ...`),
 * or a pasted `MailX-sync-recovery-key.txt` document.
 */
export function parseRecoveryKeyWords(raw: string): string[] {
  const lines = raw.split(/\r?\n/)
  if (lines.length > 1) {
    for (const line of lines) {
      const words = parseLineWords(line)
      if (words.length === 24 && words.every((word) => LOWER_ALPHA_WORD.test(word))) {
        return words
      }
    }
  }
  return parseLineWords(raw.replace(/\r?\n+/g, ' '))
}

export function normalizeRecoveryKeyInput(raw: string): string {
  return parseRecoveryKeyWords(raw).join(' ')
}

export function recoveryKeyText(words: readonly string[]): string {
  return [
    'MailX 同步恢复密钥 / MailX sync recovery key',
    '',
    '用于「设置 → 同步与备份」。忘记同步密码时，输入下面这 24 个词即可设置新密码，已同步的数据不需要重新加密。',
    'Use it in Settings → Sync & Backup. If you forget your sync passphrase, enter these 24 words to set a new one; synced data does not need to be re-encrypted.',
    '',
    '与同步密码同等重要：拿到它就能解开全部同步数据。请离线保存，不要截图、上传或发给他人。',
    'As important as your sync passphrase: it unlocks all synced data. Keep it offline — never screenshot, upload or share it.',
    '',
    words.join(' '),
    '',
  ].join('\n')
}
