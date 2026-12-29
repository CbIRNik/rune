import { MessageAttachment } from '../types/rune';

/**
 * Strict attachment sanitization & safe binary download utilities.
 *
 * Closes 1-click Stored XSS via attacker-controlled `attachment.dataUrl`:
 * - NEVER allows `javascript:`, `vbscript:`, `data:text/html`, `data:image/svg+xml`,
 *   `data:application/xhtml+xml`, `data:text/javascript`, `file:`, or external HTTP(S) URLs.
 * - Decodes validated base64 `data:` payloads into an inert `application/octet-stream` Blob
 *   before triggering `<a download>`, so even a malformed file can NEVER execute in WebView.
 */

const DANGEROUS_MIME_PREFIXES = [
  'text/html',
  'application/xhtml',
  'image/svg',
  'text/javascript',
  'application/javascript',
  'application/ecmascript',
  'text/ecmascript',
  'application/x-javascript',
  'text/xml',
  'application/xml',
];

const SAFE_IMAGE_DATA_URL_RE =
  /^data:image\/(png|jpeg|jpg|webp|gif|avif);base64,[A-Za-z0-9+/=\s]+$/i;

const GENERIC_BASE64_DATA_URL_RE =
  /^data:([a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+);base64,([A-Za-z0-9+/=\s]+)$/i;

export function isDangerousMime(mime: string): boolean {
  const lower = mime.trim().toLowerCase().split(';')[0].trim();
  if (!lower) return true;
  return DANGEROUS_MIME_PREFIXES.some((bad) => lower === bad || lower.startsWith(`${bad}+`));
}

/** Returns true ONLY for safe raster image `data:` URLs (never SVG or HTML). */
export function isSafeImageDataUrl(url: string | undefined | null): boolean {
  if (!url || typeof url !== 'string') return false;
  return SAFE_IMAGE_DATA_URL_RE.test(url.trim());
}

/**
 * Validates that a remote/rich-message `attachment.dataUrl` is a safe base64 `data:` URI
 * with a non-executable MIME type (blocks `javascript:`, `data:text/html`, `data:image/svg+xml`, etc.).
 */
export function isSafeAttachmentDataUrl(url: string | undefined | null): boolean {
  if (!url || typeof url !== 'string') return false;
  const trimmed = url.trim();
  const match = GENERIC_BASE64_DATA_URL_RE.exec(trimmed);
  if (!match) return false;
  const mime = match[1];
  return !isDangerousMime(mime);
}

/** Sanitizes an untrusted attachment object decoded from an incoming E2EE message. */
export function sanitizeAttachment(att: MessageAttachment): MessageAttachment {
  const safeFilename = sanitizeFilename(att.filename);
  const safeMime =
    typeof att.mimeType === 'string' && !isDangerousMime(att.mimeType)
      ? att.mimeType
      : 'application/octet-stream';
  const safeDataUrl =
    att.dataUrl && isSafeAttachmentDataUrl(att.dataUrl) ? att.dataUrl : undefined;
  return {
    ...att,
    filename: safeFilename,
    mimeType: safeMime,
    dataUrl: safeDataUrl,
  };
}

/** Strips path traversal components, quotes, and control chars from downloaded filenames. */
export function sanitizeFilename(raw: string | undefined | null): string {
  const parts = (raw ?? 'file').split(/[/\\]+/).filter(Boolean);
  const base = parts.length > 0 ? parts[parts.length - 1] : 'file';
  const cleaned = base
    .replace(/[\u0000-\u001f\u007f<>:"/\\|?*]+/g, '_')
    .replace(/\.{2,}/g, '_')
    .replace(/^\.+/, '')
    .trim();
  return cleaned.length > 0 ? cleaned.slice(0, 180) : 'file';
}

/** Decodes a validated base64 `data:` URI into an inert `application/octet-stream` Blob. */
export function safeDataUrlToDownloadBlob(dataUrl: string): Blob | null {
  const trimmed = dataUrl.trim();
  const match = GENERIC_BASE64_DATA_URL_RE.exec(trimmed);
  if (!match) return null;
  const mime = match[1];
  if (isDangerousMime(mime)) return null;
  const b64 = match[2].replace(/\s+/g, '');
  try {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new Blob([bytes], { type: 'application/octet-stream' });
  } catch {
    return null;
  }
}

/**
 * Triggers a safe browser download strictly from either a locally generated `blob:` URL
 * or a validated non-executable base64 `data:` URI (converted to an octet-stream `Blob`).
 * Rejects `javascript:`, `vbscript:`, `text/html`, `image/svg+xml`, and external URLs!
 */
export function triggerSafeAttachmentDownload(
  filename: string,
  url: string,
  revokeAfter = false,
): boolean {
  if (!url || typeof url !== 'string') return false;
  const trimmed = url.trim();
  const safeName = sanitizeFilename(filename);

  let downloadUrl: string;
  let shouldRevoke = revokeAfter;

  if (trimmed.startsWith('blob:')) {
    downloadUrl = trimmed;
  } else if (trimmed.startsWith('data:')) {
    const blob = safeDataUrlToDownloadBlob(trimmed);
    if (!blob) return false;
    downloadUrl = URL.createObjectURL(blob);
    shouldRevoke = true;
  } else {
    // Reject `javascript:`, `vbscript:`, `http:`, `https:`, `file:`, etc.
    return false;
  }

  const a = document.createElement('a');
  a.href = downloadUrl;
  a.download = safeName;
  a.rel = 'noopener noreferrer';
  document.body.appendChild(a);
  a.click();
  a.remove();
  if (shouldRevoke) {
    window.setTimeout(() => URL.revokeObjectURL(downloadUrl), 1000);
  }
  return true;
}
