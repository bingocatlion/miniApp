/**
 * Adapted from tweb src/components/chat/inputEditor/mediaPaste.ts.
 * Source snapshot SHA-256 and provenance are recorded in third_party/tweb/SOURCES.md.
 */
export function dragEventHasFiles(event: DragEvent): boolean {
  const types = event.dataTransfer?.types;
  if (!types) return false;
  const legacyTypes = types as unknown as { contains?: (type: string) => boolean };
  return legacyTypes.contains
    ? legacyTypes.contains('Files')
    : Array.from(types).includes('Files');
}

export function clipboardHasFile(event: ClipboardEvent): boolean {
  return clipboardHasMatchingFile(event, () => true);
}

export function clipboardHasMatchingFile(
  event: ClipboardEvent,
  matches: (file: File | null, mimeType: string) => boolean,
): boolean {
  const items = event.clipboardData?.items;
  if (!items) return false;

  for (let index = 0; index < items.length; index += 1) {
    const item = items[index];
    if (item.kind === 'file' && matches(item.getAsFile(), item.type)) return true;
  }
  return false;
}

export function shouldPreventDefaultFilePaste(
  event: ClipboardEvent,
  hasFilePasteHandler: boolean,
): boolean {
  return hasFilePasteHandler && clipboardHasFile(event);
}
