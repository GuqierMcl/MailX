import type { IconSvgElement } from '@hugeicons/react'
import {
  Calendar03Icon,
  Doc01Icon,
  File01Icon,
  FileAudioIcon,
  FileCodeIcon,
  FileVideoIcon,
  FileZipIcon,
  Image01Icon,
  Pdf01Icon,
  Ppt01Icon,
  Xls01Icon,
} from '@hugeicons/core-free-icons'
import type { AttachmentSummary } from '@/generated/accounts'

export type AttachmentVisualKind =
  | 'pdf'
  | 'image'
  | 'spreadsheet'
  | 'document'
  | 'presentation'
  | 'archive'
  | 'calendar'
  | 'code'
  | 'audio'
  | 'video'
  | 'generic'

export type AttachmentVisual = {
  kind: AttachmentVisualKind
  icon: IconSvgElement
  iconClass: string
}

const PREVIEWABLE_IMAGE_EXTENSIONS = new Set([
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'avif', 'bmp', 'ico', 'tif', 'tiff',
  'svg', 'tga', 'qoi', 'pnm', 'ppm', 'pgm', 'pbm', 'hdr', 'dds', 'ff',
])
// HEIC/HEIF cannot render natively in Windows WebView2 or Linux WebKitGTK;
// keep their image icon while leaving lightbox preview off so users save them
// cleanly instead of hitting a broken preview.
const NON_PREVIEWABLE_IMAGE_EXTENSIONS = new Set(['heic', 'heif'])
const NON_PREVIEWABLE_IMAGE_MIMES = new Set(['image/heic', 'image/heif'])
const ARCHIVE_EXTENSIONS = new Set(['zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz'])
const DOC_EXTENSIONS = new Set(['doc', 'docx', 'rtf', 'odt', 'pages'])
const SHEET_EXTENSIONS = new Set(['xls', 'xlsx', 'csv', 'ods', 'numbers', 'tsv'])
const SLIDE_EXTENSIONS = new Set(['ppt', 'pptx', 'odp', 'key'])
const AUDIO_EXTENSIONS = new Set(['mp3', 'wav', 'flac', 'aac', 'm4a', 'ogg', 'opus'])
const VIDEO_EXTENSIONS = new Set(['mp4', 'mov', 'mkv', 'webm', 'avi', 'm4v'])
const CODE_EXTENSIONS = new Set([
  'txt', 'md', 'json', 'yaml', 'yml', 'toml', 'xml', 'html', 'htm', 'css',
  'js', 'jsx', 'ts', 'tsx', 'rs', 'py', 'go', 'java', 'c', 'cpp', 'h', 'sh', 'sql', 'log',
])

function fileExtension(filename: string | null | undefined): string {
  if (!filename) return ''
  const trimmed = filename.trim()
  const dot = trimmed.lastIndexOf('.')
  if (dot <= 0 || dot === trimmed.length - 1) return ''
  return trimmed.slice(dot + 1).toLowerCase()
}

export function isPreviewableImageAttachment(attachment: Pick<AttachmentSummary, 'filename' | 'mimeType'>): boolean {
  const mime = (attachment.mimeType || '').trim().toLowerCase()
  const ext = fileExtension(attachment.filename)
  if (NON_PREVIEWABLE_IMAGE_MIMES.has(mime) || NON_PREVIEWABLE_IMAGE_EXTENSIONS.has(ext)) {
    return false
  }
  if (mime.startsWith('image/')) return true
  return PREVIEWABLE_IMAGE_EXTENSIONS.has(ext)
}

export function classifyAttachmentVisual(attachment: Pick<AttachmentSummary, 'filename' | 'mimeType'>): AttachmentVisual {
  const ext = fileExtension(attachment.filename)
  const mime = (attachment.mimeType || '').trim().toLowerCase()

  if (ext === 'pdf' || mime === 'application/pdf') {
    return { kind: 'pdf', icon: Pdf01Icon, iconClass: 'text-red-600 dark:text-red-400' }
  }
  if (
    mime.startsWith('image/')
    || PREVIEWABLE_IMAGE_EXTENSIONS.has(ext)
    || NON_PREVIEWABLE_IMAGE_EXTENSIONS.has(ext)
  ) {
    return { kind: 'image', icon: Image01Icon, iconClass: 'text-emerald-600 dark:text-emerald-400' }
  }
  if (SHEET_EXTENSIONS.has(ext) || mime.includes('spreadsheet') || mime.includes('excel') || mime === 'text/csv') {
    return { kind: 'spreadsheet', icon: Xls01Icon, iconClass: 'text-green-600 dark:text-green-400' }
  }
  if (DOC_EXTENSIONS.has(ext) || mime.includes('wordprocessingml') || mime === 'application/msword') {
    return { kind: 'document', icon: Doc01Icon, iconClass: 'text-blue-600 dark:text-blue-400' }
  }
  if (SLIDE_EXTENSIONS.has(ext) || mime.includes('presentationml') || mime.includes('powerpoint')) {
    return { kind: 'presentation', icon: Ppt01Icon, iconClass: 'text-orange-600 dark:text-orange-400' }
  }
  if (ARCHIVE_EXTENSIONS.has(ext) || mime.includes('zip') || mime.includes('compressed') || mime.includes('tar')) {
    return { kind: 'archive', icon: FileZipIcon, iconClass: 'text-amber-600 dark:text-amber-400' }
  }
  if (ext === 'ics' || mime === 'text/calendar') {
    return { kind: 'calendar', icon: Calendar03Icon, iconClass: 'text-indigo-600 dark:text-indigo-400' }
  }
  if (AUDIO_EXTENSIONS.has(ext) || mime.startsWith('audio/')) {
    return { kind: 'audio', icon: FileAudioIcon, iconClass: 'text-purple-600 dark:text-purple-400' }
  }
  if (VIDEO_EXTENSIONS.has(ext) || mime.startsWith('video/')) {
    return { kind: 'video', icon: FileVideoIcon, iconClass: 'text-pink-600 dark:text-pink-400' }
  }
  if (CODE_EXTENSIONS.has(ext) || mime.startsWith('text/')) {
    return { kind: 'code', icon: FileCodeIcon, iconClass: 'text-slate-600 dark:text-slate-400' }
  }
  return { kind: 'generic', icon: File01Icon, iconClass: 'text-muted-foreground' }
}

/**
 * Truncates long filenames in the middle while preserving the file extension
 * (including common double extensions like `.tar.gz`), keeping short names intact.
 */
export function middleTruncateFilename(filename: string, maxChars = 32): string {
  const chars = Array.from(filename)
  if (chars.length <= maxChars || maxChars < 10) return filename

  // Detect extension (supporting `.tar.gz`, `.tar.bz2`, `.tar.xz`).
  const lower = filename.toLowerCase()
  let extLen = 0
  for (const compound of ['.tar.gz', '.tar.bz2', '.tar.xz']) {
    if (lower.endsWith(compound) && chars.length > compound.length + 1) {
      extLen = compound.length
      break
    }
  }
  if (extLen === 0) {
    const dotIndex = chars.lastIndexOf('.')
    if (dotIndex > 0 && dotIndex >= chars.length - 10 && dotIndex < chars.length - 1) {
      extLen = chars.length - dotIndex
    }
  }

  const ext = extLen > 0 ? chars.slice(chars.length - extLen).join('') : ''
  const stemChars = extLen > 0 ? chars.slice(0, chars.length - extLen) : chars
  const budget = maxChars - extLen - 1 // 1 char for '…'
  if (budget <= 4) {
    return `${chars.slice(0, Math.max(1, maxChars - 1)).join('')}…`
  }
  const head = Math.ceil(budget * 0.65)
  const tail = Math.max(1, budget - head)
  if (stemChars.length <= head + tail) return filename
  return `${stemChars.slice(0, head).join('')}…${stemChars.slice(stemChars.length - tail).join('')}${ext}`
}
