/**
 * Hook managing safe attachment URL resolution (`dataUrl` validation + daemon E2EE blob download
 * + bounded 120-entry `blob:` ObjectURL LRU cache with revocation on eviction/clear).
 */

import { useCallback, useEffect, useRef } from 'react';
import { daemonClient, isHex64 } from '../api/daemonClient';
import { resolveSafeBlobMimeType } from '../state/appHelpers';
import { isSafeAttachmentDataUrl } from '../utils/safeDownload';

const MAX_RESOLVED_MEDIA_CACHE = 120;

export function useAttachmentResolver() {
  const resolvedMediaCacheRef = useRef<Map<string, string>>(new Map());

  const clearResolvedMediaCache = useCallback(() => {
    for (const url of resolvedMediaCacheRef.current.values()) {
      if (url.startsWith('blob:')) {
        URL.revokeObjectURL(url);
      }
    }
    resolvedMediaCacheRef.current.clear();
  }, []);

  useEffect(() => () => clearResolvedMediaCache(), [clearResolvedMediaCache]);

  const resolveAttachmentUrl = useCallback(
    async (
      attachment: { id: string; dataUrl?: string; blobRefJson?: string; mimeType?: string },
      senderId: string,
    ): Promise<string | null> => {
      if (attachment.dataUrl) {
        return isSafeAttachmentDataUrl(attachment.dataUrl) ? attachment.dataUrl.trim() : null;
      }
      const cacheKey = attachment.blobRefJson || attachment.id;
      const cached = resolvedMediaCacheRef.current.get(cacheKey);
      if (cached) return cached;
      if (!attachment.blobRefJson || !daemonClient.isConnected()) return null;
      try {
        const peerOwner = senderId !== 'me' && isHex64(senderId) ? senderId : null;
        const evs = await daemonClient.sendCommand({
          type: 'download_file_blob',
          blob_ref_json: attachment.blobRefJson,
          peer_owner: peerOwner,
        });
        const dl = evs.find((e) => e.type === 'file_blob_downloaded');
        if (!dl || dl.type !== 'file_blob_downloaded') return null;
        const binary = window.atob(dl.data_b64);
        const bytes = new Uint8Array(binary.length);
        for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
        const resolvedMime = resolveSafeBlobMimeType(
          bytes,
          dl.mime_type || attachment.mimeType,
        );
        const blob = new Blob([bytes], { type: resolvedMime });
        const objectUrl = URL.createObjectURL(blob);
        const mediaCache = resolvedMediaCacheRef.current;
        if (mediaCache.size >= MAX_RESOLVED_MEDIA_CACHE) {
          const oldestKey = mediaCache.keys().next().value;
          if (oldestKey !== undefined) {
            const oldestUrl = mediaCache.get(oldestKey);
            mediaCache.delete(oldestKey);
            if (oldestUrl && oldestUrl.startsWith('blob:')) {
              URL.revokeObjectURL(oldestUrl);
            }
          }
        }
        mediaCache.set(cacheKey, objectUrl);
        return objectUrl;
      } catch {
        return null;
      }
    },
    [],
  );

  return {
    resolvedMediaCacheRef,
    clearResolvedMediaCache,
    resolveAttachmentUrl,
  };
}
