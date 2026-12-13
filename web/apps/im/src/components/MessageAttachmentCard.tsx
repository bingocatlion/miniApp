import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import type { MessageAttachment, ReadAttachment, ReadAttachmentRange } from '../chat/contracts';
import { supportsInlineAttachment } from '../chat/attachmentTypes';
import { attachmentUnavailable, openAttachmentMedia, type AttachmentMediaSource } from '../chat/attachmentMediaSource';

const typeLabels: Record<MessageAttachment['kind'], string> = {
  photo: '图片', video: '视频', audio: '音频', file: '文件',
};
const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB', 'EiB'];
const number = new Intl.NumberFormat('zh-CN', { maximumFractionDigits: 1 });

/** Releases every active local copy owned by an attachment card. */
function releaseObjectUrls(activeUrls: Map<string, ReturnType<typeof setTimeout> | null>) {
  for (const [url, timer] of activeUrls) {
    if (timer !== null) clearTimeout(timer);
    URL.revokeObjectURL(url);
  }
  activeUrls.clear();
}

/** Stops playback and clears buffered media when the viewer releases its player. */
function disposePreviewPlayer(player: HTMLMediaElement | null) {
  if (!player) return;
  return () => {
    player.pause();
    player.removeAttribute('src');
    player.load();
  };
}

/** Formats byte counts without converting the original Wire2 i64 to a JavaScript Number. */
function sizeLabel(value: string): string {
  const bytes = BigInt(value);
  let unit = 0;
  let scale = 1n;
  while (unit + 1 < units.length && bytes >= scale * 1024n) {
    scale *= 1024n;
    unit += 1;
  }
  const tenths = (bytes * 10n + scale / 2n) / scale;
  return `${number.format(Number(tenths) / 10)} ${units[unit]}`;
}

/** Supplies the filename when assistive technology announces feedback outside its card. */
function attachmentFeedback(fileName: string, message: string) {
  return <><bdi className="visually-hidden">{fileName}。</bdi><span>{message}</span></>;
}

/** Displays authenticated metadata and manages object URLs within this conversation. */
export function MessageAttachmentCard({ attachment, read, readRange }: {
  attachment: MessageAttachment; read?: ReadAttachment; readRange?: ReadAttachmentRange;
}) {
  const kind = typeLabels[attachment.kind];
  const card = useRef<HTMLDivElement>(null);
  const pending = useRef<{ controller: AbortController; trigger: HTMLButtonElement; inline: boolean } | null>(null);
  const urls = useRef(new Map<string, ReturnType<typeof setTimeout> | null>());
  const mediaSource = useRef<AttachmentMediaSource | null>(null);
  const [reading, setReading] = useState<'preview' | 'download' | null>(null);
  const busy = reading !== null;
  const [error, setError] = useState('');
  const [preview, setPreview] = useState<string>();
  const [previewFailed, setPreviewFailed] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const restoreOpener = useRef(false);
  const viewer = useRef<HTMLDialogElement>(null);
  const closeControl = useRef<HTMLButtonElement>(null);
  const downloadControl = useRef<HTMLButtonElement>(null);
  const cancelControl = useRef<HTMLButtonElement>(null);
  const fileNameId = useId();
  const previewTitle = useId();
  const media = attachment.kind;
  const canPreview = supportsInlineAttachment(media, attachment.mimeType)
    && (media === 'photo' || ((media === 'video' || media === 'audio')
      && Boolean(document.createElement(media).canPlayType(attachment.mimeType))));
  const rangeReader = media === 'audio' || media === 'video' ? readRange : undefined;

  /** Removes the preview source and cancels any ongoing reads. */
  const releasePreview = (url: string): boolean => {
    if (mediaSource.current?.url === url) {
      mediaSource.current.close();
      mediaSource.current = null;
      return true;
    }
    if (!urls.current.delete(url)) return false;
    URL.revokeObjectURL(url);
    return true;
  };

  // The current reader and file metadata own the transfer and any derived URLs.
  useLayoutEffect(() => {
    const activeUrls = urls.current;
    setReading(null);
    setError('');
    setPreview(undefined);
    setPreviewFailed(false);
    return () => {
      if (viewer.current?.open) {
        restoreOpener.current = true;
        viewer.current.close();
      }
      pending.current?.controller.abort();
      pending.current = null;
      mediaSource.current?.close();
      mediaSource.current = null;
      releaseObjectUrls(activeUrls);
    };
  }, [read, rangeReader, attachment.fileId, attachment.kind, attachment.mimeType, attachment.sizeBytes]);

  // React can commit the preview after focus has moved to another part of the workspace.
  useLayoutEffect(() => {
    const dialog = viewer.current;
    if (!preview || !dialog) return;
    const openDialog = document.querySelector('dialog[open]');
    if (!card.current?.contains(document.activeElement) || openDialog) {
      releasePreview(preview);
      setPreview(undefined);
      if (openDialog) setError('请关闭当前弹窗后再预览。');
      return;
    }
    dialog.showModal();
    closeControl.current?.focus({ preventScroll: true });
    return () => dialog.close();
  }, [preview]);

  useLayoutEffect(() => {
    if (!previewFailed || document.activeElement === cancelControl.current) return;
    (downloadControl.current ?? closeControl.current)?.focus({ preventScroll: true });
  }, [previewFailed]);

  useLayoutEffect(() => {
    if (!preview && !busy && restoreOpener.current) {
      restoreOpener.current = false;
      (opener.current ?? card.current)?.focus({ preventScroll: true });
    }
  }, [preview, busy]);

  /** Stops the transfer and restores focus only for an explicit cancellation. */
  const cancel = (restoreFocus: boolean) => {
    const request = pending.current;
    if (!request) return;
    pending.current = null;
    request.controller.abort();
    setReading(null);
    if (restoreFocus) request.trigger.focus({ preventScroll: true });
  };

  /** Releases the preview bytes when the visitor closes playback. */
  const closePreview = () => {
    if (preview) {
      if (pending.current) cancel(false);
      viewer.current?.close();
      releasePreview(preview);
      restoreOpener.current = true;
      setPreview(undefined);
      setPreviewFailed(false);
    }
  };

  /** Stops a failed decoder and leaves the original file available in the same dialog. */
  const failPreview = () => {
    if (preview && releasePreview(preview)) setPreviewFailed(true);
  };

  /** Keeps focus within image and fallback controls while leaving native player keys available. */
  const onPreviewKey = (event: KeyboardEvent<HTMLDialogElement>) => {
    if (event.key === 'Escape') event.stopPropagation();
    if ((media !== 'photo' && !previewFailed) || event.key !== 'Tab' || event.altKey || event.ctrlKey || event.metaKey) return;
    const controls = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    const current = controls.findIndex((control) => control === document.activeElement);
    const step = event.shiftKey ? -1 : 1;
    const start = event.shiftKey ? controls.length - 1 : 0;
    const next = current < 0 ? start : (current + step + controls.length) % controls.length;
    event.preventDefault();
    controls[next]?.focus({ preventScroll: true });
  };

  /** Requests an authenticated file transfer and creates a short-lived local URL. */
  const open = async (inline: boolean, trigger: HTMLButtonElement) => {
    if (inline ? !canPreview || !!preview || (!read && !rangeReader) : !read) return;
    if (pending.current) {
      if (inline || !pending.current.inline) return;
      cancel(false);
    }
    if (inline) trigger.focus({ preventScroll: true });
    const controller = new AbortController();
    const request = { controller, trigger, inline };
    pending.current = request;
    setReading(inline ? 'preview' : 'download');
    setError('');
    try {
      if (inline && rangeReader) {
        const source = await openAttachmentMedia(attachment, rangeReader, controller.signal, (sourceUrl) => {
          if (mediaSource.current?.url !== sourceUrl) return;
          cancel(false);
          releasePreview(sourceUrl);
          releaseObjectUrls(urls.current);
          viewer.current?.close();
          restoreOpener.current = true;
          setPreview(undefined);
          setPreviewFailed(false);
          setError('此附件当前不可读取。');
        });
        if (controller.signal.aborted) { source?.close(); return; }
        if (source) {
          mediaSource.current = source;
          setPreview(source.url);
          return;
        }
      }
      if (!read) throw new Error('Attachment reader is unavailable');
      const bytes = await read(attachment, controller.signal);
      if (controller.signal.aborted) return;
      if (BigInt(bytes.byteLength) !== BigInt(attachment.sizeBytes)) throw new Error('Unexpected attachment size');
      const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)], {
        type: inline ? attachment.mimeType : 'application/octet-stream',
      }));
      if (inline) {
        urls.current.set(url, null);
        setPreview(url);
      } else {
        urls.current.set(url, setTimeout(() => {
          URL.revokeObjectURL(url);
          urls.current.delete(url);
        }, 1000));
        const link = document.createElement('a');
        link.href = url;
        link.download = attachment.fileName;
        link.click();
      }
    } catch (failure) {
      if (controller.signal.aborted) return;
      if (attachmentUnavailable(failure)) {
        closePreview();
        releaseObjectUrls(urls.current);
        setError('此附件当前不可读取。');
      } else {
        setError('暂时无法读取附件，请重试。');
      }
    } finally {
      if (pending.current === request) {
        pending.current = null;
        // Preserve the keyboard position when settlement removes the focused Cancel button.
        if (document.activeElement === cancelControl.current) trigger.focus({ preventScroll: true });
        setReading(null);
      }
    }
  };

  const readingStatus = busy && attachmentFeedback(attachment.fileName, '正在读取附件');
  const cardReading = busy && !preview;
  return <div ref={card} role="group" tabIndex={-1} className="message-attachment" aria-label={`${kind}附件`}
    aria-describedby={fileNameId}
    onBlur={(event) => {
      if (pending.current?.inline && !event.currentTarget.contains(event.relatedTarget)) cancel(false);
    }}>
    <bdi id={fileNameId} className="message-attachment-name">{attachment.fileName}</bdi>
    <div className="message-attachment-details">
      <span>{kind}</span><span>{sizeLabel(attachment.sizeBytes)}</span>
    </div>
    {(read || rangeReader) && <div className="message-attachment-actions">
      {canPreview && <button ref={opener} type="button" aria-describedby={fileNameId} aria-disabled={busy}
        onClick={(event) => void open(true, event.currentTarget)}>预览</button>}
      {read && <button type="button" aria-describedby={fileNameId} aria-disabled={reading === 'download'}
        onClick={(event) => void open(false, event.currentTarget)}>下载</button>}
      {cardReading && <button ref={cancelControl} type="button" aria-describedby={fileNameId} onClick={() => cancel(true)}>取消读取</button>}
    </div>}
    {!read && !rangeReader && <span className="message-attachment-details">当前版本暂不支持读取附件。</span>}
    {(read || rangeReader) && media !== 'file' && !canPreview && <span className="message-attachment-details">此浏览器无法预览该格式。</span>}
    <span role="status" aria-atomic="true" className={cardReading ? undefined : 'visually-hidden'}>{cardReading && readingStatus}</span>
    {error && !preview && <span role="alert">{attachmentFeedback(attachment.fileName, error)}</span>}
    {preview && createPortal(<dialog ref={viewer} className="attachment-preview-dialog" aria-labelledby={previewTitle}
      onCancel={(event) => { event.preventDefault(); closePreview(); }} onKeyDown={onPreviewKey}>
      <div className="attachment-preview-header">
        <h2 id={previewTitle}><bdi>{attachment.fileName}</bdi></h2>
        <button ref={closeControl} type="button" aria-describedby={previewTitle} onClick={closePreview}>关闭预览</button>
      </div>
      {!previewFailed && <>
        {media === 'photo' && <img src={preview} alt={attachment.fileName} onError={failPreview} />}
        {media === 'video' && <video ref={disposePreviewPlayer} src={preview} controls playsInline preload="metadata"
          crossOrigin={mediaSource.current?.url === preview ? 'anonymous' : undefined} aria-label={attachment.fileName} onError={failPreview} />}
        {media === 'audio' && <audio ref={disposePreviewPlayer} src={preview} controls preload="metadata"
          crossOrigin={mediaSource.current?.url === preview ? 'anonymous' : undefined} aria-label={attachment.fileName} onError={failPreview} />}
      </>}
      <div className="attachment-preview-actions">
        {(error || previewFailed) && <p role="alert">{attachmentFeedback(attachment.fileName, error || '无法预览此附件。')}</p>}
        <div className="message-attachment-actions">
          {read && <button ref={downloadControl} type="button" aria-describedby={previewTitle} aria-disabled={busy}
            onClick={(event) => void open(false, event.currentTarget)}>下载原文件</button>}
          {busy && <button ref={cancelControl} type="button" aria-describedby={previewTitle} onClick={() => cancel(true)}>取消读取</button>}
        </div>
        <span role="status" aria-atomic="true" className={busy ? undefined : 'visually-hidden'}>{readingStatus}</span>
      </div>
    </dialog>, document.body)}
  </div>;
}
