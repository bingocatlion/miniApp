import type { MessageAttachment } from './contracts';

const playableTypes = {
  photo: ['image/avif', 'image/gif', 'image/jpeg', 'image/png', 'image/webp'],
  video: ['video/mp4', 'video/ogg', 'video/quicktime', 'video/webm'],
  audio: ['audio/aac', 'audio/flac', 'audio/mp4', 'audio/mpeg', 'audio/ogg', 'audio/wav', 'audio/webm', 'audio/x-wav'],
};

/** Allows only recognized inert browser media types to open inline. */
export function supportsInlineAttachment(kind: MessageAttachment['kind'], mime: string): boolean {
  return kind !== 'file' && playableTypes[kind].includes(mime);
}
