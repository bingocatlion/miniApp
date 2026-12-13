import { describe, expect, it } from 'vitest';
import {
  clipboardHasFile,
  clipboardHasMatchingFile,
  dragEventHasFiles,
  shouldPreventDefaultFilePaste,
} from './mediaPaste';

describe('dragEventHasFiles', () => {
  it('should_detect_file_drag_when_webkit_exposes_array_types', () => {
    // given
    const event = {
      dataTransfer: { types: ['Files', 'text/plain'] },
    } as unknown as DragEvent;

    // when
    const hasFiles = dragEventHasFiles(event);

    // then
    expect(hasFiles).toBe(true);
  });

  it('should_detect_file_drag_when_webkit_exposes_dom_string_list', () => {
    // given
    const event = {
      dataTransfer: { types: { contains: (type: string) => type === 'Files' } },
    } as unknown as DragEvent;

    // when
    const hasFiles = dragEventHasFiles(event);

    // then
    expect(hasFiles).toBe(true);
  });

  it('should_return_false_when_drag_has_no_file_types', () => {
    // given
    const event = { dataTransfer: { types: ['text/plain'] } } as unknown as DragEvent;

    // when
    const hasFiles = dragEventHasFiles(event);

    // then
    expect(hasFiles).toBe(false);
  });
});

describe('clipboardHasFile', () => {
  it('should_detect_clipboard_file_item', () => {
    // given
    const file = new File(['image'], 'image.png', { type: 'image/png' });
    const event = {
      clipboardData: {
        items: [{ kind: 'file', type: file.type, getAsFile: () => file }],
      },
    } as unknown as ClipboardEvent;

    // when
    const hasFile = clipboardHasFile(event);

    // then
    expect(hasFile).toBe(true);
  });

  it('should_ignore_text_clipboard_items', () => {
    // given
    const event = {
      clipboardData: { items: [{ kind: 'string', type: 'text/plain', getAsFile: () => null }] },
    } as unknown as ClipboardEvent;

    // when
    const hasFile = clipboardHasFile(event);

    // then
    expect(hasFile).toBe(false);
  });

  it('should_return_false_when_clipboard_data_is_missing', () => {
    // given
    const event = {} as ClipboardEvent;

    // when
    const hasFile = clipboardHasFile(event);

    // then
    expect(hasFile).toBe(false);
  });
});

describe('clipboardHasMatchingFile', () => {
  it('should_match_file_items_by_media_type', () => {
    // given
    const file = new File(['image'], 'image.png', { type: 'image/png' });
    const event = {
      clipboardData: { items: [{ kind: 'file', type: file.type, getAsFile: () => file }] },
    } as unknown as ClipboardEvent;

    // when
    const hasImage = clipboardHasMatchingFile(event, (_candidate, mimeType) => mimeType.startsWith('image/'));

    // then
    expect(hasImage).toBe(true);
    expect(clipboardHasMatchingFile(event, (_candidate, mimeType) => mimeType === 'audio/mpeg')).toBe(false);
  });
});

describe('shouldPreventDefaultFilePaste', () => {
  it('should_prevent_file_paste_when_handler_is_available', () => {
    // given
    const event = {
      clipboardData: {
        items: [{ kind: 'file', type: 'image/png', getAsFile: () => new File(['image'], 'image.png') }],
      },
    } as unknown as ClipboardEvent;

    // when
    const shouldPrevent = shouldPreventDefaultFilePaste(event, true);

    // then
    expect(shouldPrevent).toBe(true);
  });

  it('should_leave_file_paste_untouched_without_handler', () => {
    // given
    const event = {
      clipboardData: {
        items: [{ kind: 'file', type: 'image/png', getAsFile: () => new File(['image'], 'image.png') }],
      },
    } as unknown as ClipboardEvent;

    // when
    const shouldPrevent = shouldPreventDefaultFilePaste(event, false);

    // then
    expect(shouldPrevent).toBe(false);
  });
});
