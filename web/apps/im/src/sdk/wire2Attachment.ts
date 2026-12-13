import type { MessageAttachment } from '../chat/contracts';
import { supportsInlineAttachment } from '../chat/attachmentTypes';
const kinds: ReadonlyMap<string, MessageAttachment['kind']> = new Map([
  ['MEDIA_TYPE_PHOTO', 'photo'], ['MEDIA_TYPE_VIDEO', 'video'],
  ['MEDIA_TYPE_AUDIO', 'audio'], ['MEDIA_TYPE_FILE', 'file'],
]);

/** Reads only object-valued fields from the SDK's ProtoJSON content. */
function record(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? value as Record<string, unknown> : undefined;
}

/** Returns canonical PLAIN metadata without carrying object URLs or interpreting filenames as markup. */
export function projectWire2Attachment(value: unknown): { attachment: MessageAttachment; caption: string } | undefined {
  const media = record(value);
  const file = record(media?.file);
  const kind = typeof media?.type === 'string' ? kinds.get(media.type) : undefined;
  if (!file || !kind) return undefined;
  const { fileId, size, mimeType } = file;
  if (typeof fileId !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(fileId)
    || fileId === '00000000-0000-0000-0000-000000000000'
    || typeof size !== 'string' || !/^[1-9][0-9]{0,18}$/.test(size) || BigInt(size) > 9223372036854775807n
    || typeof mimeType !== 'string' || mimeType.length > 100 || !/^[a-z0-9][a-z0-9.+-]*\/[a-z0-9][a-z0-9.+-]*$/.test(mimeType)) {
    return undefined;
  }
  const name = record(media?.attributes)?.fileName;
  const fileName = typeof name === 'string' && name.trim() && [...name].length <= 255
    && !/[\/\\\p{Cc}\p{Bidi_Control}]/u.test(name) ? name : '附件';
  const displayKind = supportsInlineAttachment(kind, mimeType) ? kind : 'file';
  return {
    attachment: { kind: displayKind, fileId, fileName, mimeType, sizeBytes: size },
    caption: typeof media?.caption === 'string' ? media.caption : '',
  };
}
