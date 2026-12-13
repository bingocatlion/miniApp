import { useRef, type ReactNode } from 'react';
import { Button } from '@astryxdesign/core';
import { useFileDropTarget } from './useFileDropTarget';

export interface AttachmentDropZoneProps {
  onFiles(files: File[]): void;
  children?: ReactNode;
  externalDropTarget?: boolean;
}

/** Provides the file picker, clipboard handling and drop target for attachments. */
export function AttachmentDropZone({ onFiles, children, externalDropTarget }: AttachmentDropZoneProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const { isDragging, handlers } = useFileDropTarget(externalDropTarget ? undefined : onFiles);

  /** Queues only actual files from the picker or clipboard. */
  const accept = (files: File[]) => {
    if (files.length > 0) onFiles(files);
  };

  /** Intercepts paste only when an attachment is available to enqueue. */
  const onPaste = (event: React.ClipboardEvent<HTMLElement>) => {
    const clipboard = event.clipboardData;
    const listedFiles = Array.from(clipboard?.files ?? []);
    const files = listedFiles.length > 0 ? listedFiles : Array.from(clipboard?.items ?? [])
      .filter((item) => item.kind === 'file')
      .map((item) => item.getAsFile())
      .filter((file): file is File => file !== null);
    if (files.length === 0) return;
    event.preventDefault();
    accept(files);
  };

  const onInputChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    accept(Array.from(event.currentTarget.files ?? []));
    event.currentTarget.value = '';
  };

  return (
    <section
      aria-label="附件选择"
      className={`attachment-dropzone${children ? ' is-compact' : ''}${isDragging ? ' is-dragging' : ''}`}
      data-dragging={isDragging}
      {...(!externalDropTarget && handlers)}
      onPaste={onPaste}
      tabIndex={children ? undefined : 0}
    >
      <input
        ref={inputRef}
        aria-label="上传文件"
        className="visually-hidden"
        multiple
        onChange={onInputChange}
        type="file"
      />
      {children ? <>
        <button type="button" className="composer-attach" aria-label="添加附件" title="添加附件" onClick={() => inputRef.current?.click()}>
          <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round">
            <path d="m8 13 6.5-6.5a2.5 2.5 0 0 1 3.5 3.5l-8 8a4 4 0 0 1-5.7-5.7l8.5-8.5"/>
          </svg>
        </button>
        {children}
      </> : <>
        <span>{isDragging ? '松开放入文件' : '拖放或粘贴文件，也可选择文件'}</span>
        <Button label="浏览文件" onClick={() => inputRef.current?.click()} />
        <span className="attachment-help">文件会在选择后进入待上传队列。</span>
      </>}
    </section>
  );
}
