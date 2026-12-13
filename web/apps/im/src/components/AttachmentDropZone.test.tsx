import { createEvent, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { AttachmentDropZone } from './AttachmentDropZone';

describe('AttachmentDropZone', () => {
  it('should_forward_dropped_files_to_attachment_queue', () => {
    // given
    const onFiles = vi.fn();
    const file = new File(['content'], 'notes.txt', { type: 'text/plain' });
    render(<AttachmentDropZone onFiles={onFiles} />);
    const target = screen.getByRole('region', { name: '附件选择' });

    // when
    fireEvent.drop(target, {
      dataTransfer: { types: ['Files'], files: [file] },
    });

    // then
    expect(onFiles).toHaveBeenCalledOnce();
    expect(onFiles).toHaveBeenCalledWith([file]);
  });

  it('should_forward_pasted_file_and_prevent_text_insertion', () => {
    // given
    const onFiles = vi.fn();
    const file = new File(['image'], 'image.png', { type: 'image/png' });
    render(<AttachmentDropZone onFiles={onFiles} />);
    const target = screen.getByRole('region', { name: '附件选择' });

    // when
    const paste = createEvent.paste(target, {
      clipboardData: {
        items: [{ kind: 'file', type: file.type, getAsFile: () => file }],
      },
    });
    fireEvent(target, paste);

    // then
    expect(paste.defaultPrevented).toBe(true);
    expect(onFiles).toHaveBeenCalledOnce();
    expect(onFiles).toHaveBeenCalledWith([file]);
  });

  it('should_preserve_normal_paste_when_the_clipboard_file_cannot_be_materialized', () => {
    const onFiles = vi.fn();
    render(<AttachmentDropZone onFiles={onFiles} />);
    const target = screen.getByRole('region', { name: '附件选择' });
    const paste = createEvent.paste(target, {
      clipboardData: {
        items: [
          { kind: 'file', type: 'image/png', getAsFile: () => null },
          { kind: 'string', type: 'text/plain' },
        ],
      },
    });

    fireEvent(target, paste);

    expect(paste.defaultPrevented).toBe(false);
    expect(onFiles).not.toHaveBeenCalled();
  });

  it('should_forward_selected_file_and_allow_selecting_it_again', () => {
    // given
    const onFiles = vi.fn();
    const file = new File(['content'], 'notes.txt', { type: 'text/plain' });
    render(<AttachmentDropZone onFiles={onFiles} />);
    const input = screen.getByLabelText('上传文件');

    // when
    fireEvent.change(input, { target: { files: [file] } });

    // then
    expect(onFiles).toHaveBeenCalledOnce();
    expect(onFiles).toHaveBeenCalledWith([file]);
    expect(input).toHaveValue('');
  });
});
