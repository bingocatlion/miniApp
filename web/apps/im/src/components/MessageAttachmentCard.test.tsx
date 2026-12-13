import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { MessageAttachment } from '../chat/contracts';
import { MessageAttachmentCard } from './MessageAttachmentCard';

const picture: MessageAttachment = {
  kind: 'photo', fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', fileName: '照片.png',
  mimeType: 'image/png', sizeBytes: '3',
};

/** Replaces browser object URL operations without substituting any attachment state. */
function objectUrls() {
  const create = vi.fn((_blob: Blob) => 'blob:attachment-fixture');
  const revoke = vi.fn();
  class TestUrl extends URL {
    static createObjectURL = create;
    static revokeObjectURL = revoke;
  }
  vi.stubGlobal('URL', TestUrl);
  return { create, revoke };
}

beforeEach(() => {
  Object.defineProperties(HTMLDialogElement.prototype, {
    showModal: { configurable: true, value(this: HTMLDialogElement) { this.setAttribute('open', ''); } },
    close: { configurable: true, value(this: HTMLDialogElement) { this.removeAttribute('open'); } },
  });
});
afterEach(() => {
  cleanup();
  Reflect.deleteProperty(HTMLDialogElement.prototype, 'showModal');
  Reflect.deleteProperty(HTMLDialogElement.prototype, 'close');
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it('should expose the file behind each attachment action and name the file in read status', async () => {
  objectUrls();
  const scan = { ...picture, fileName: '扫描件.png', fileId: '8f68b841-9d19-4773-8dd3-d2117967f4e9' };
  let complete!: (bytes: Uint8Array<ArrayBuffer>) => void;
  const read = vi.fn(() => new Promise<Uint8Array<ArrayBuffer>>((resolve) => { complete = resolve; }));
  render(<>
    <MessageAttachmentCard attachment={picture} read={read} />
    <MessageAttachmentCard attachment={scan} read={read} />
  </>);
  const [first, second] = screen.getAllByRole('group', { name: '图片附件' }).map((group) => within(group));
  for (const [card, file] of [[first, picture], [second, scan]] as const) {
    expect(card.getByRole('button', { name: '预览' })).toHaveAccessibleDescription(file.fileName);
    expect(card.getByRole('button', { name: '下载' })).toHaveAccessibleDescription(file.fileName);
  }
  const status = second.getByRole('status');
  expect(status.textContent).toBe('');
  fireEvent.click(second.getByRole('button', { name: '预览' }));
  expect(second.getByRole('status')).toBe(status);
  expect(status).toHaveTextContent('扫描件.png。正在读取附件');
  expect(second.getByRole('button', { name: '取消读取' })).toHaveAccessibleDescription(scan.fileName);
  await act(async () => { complete(Uint8Array.of(1, 2, 3)); });
  const dialog = within(await screen.findByRole('dialog', { name: scan.fileName }));
  expect(dialog.getByRole('button', { name: '下载原文件' })).toHaveAccessibleDescription(scan.fileName);
  expect(status.textContent).toBe('');
});

it('should preview authorized image bytes and revoke its URL when the viewer closes', async () => {
  const urls = objectUrls();
  const read = vi.fn(async () => Uint8Array.of(1, 2, 3));
  render(<MessageAttachmentCard attachment={picture} read={read} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const image = await screen.findByRole('img', { name: '照片.png' });
  expect(image).toHaveAttribute('src', 'blob:attachment-fixture');
  expect(read).toHaveBeenCalledExactlyOnceWith(picture, expect.any(AbortSignal));
  expect(urls.create.mock.calls[0][0]).toMatchObject({ type: 'image/png', size: 3 });
  fireEvent.click(screen.getByRole('button', { name: '关闭预览' }));
  expect(screen.queryByRole('img')).toBeNull();
  expect(urls.revoke).toHaveBeenCalledExactlyOnceWith('blob:attachment-fixture');
});

it('should dismiss a loaded preview and discard a late download when its read capability is withdrawn', async () => {
  const urls = objectUrls();
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  let resolve!: (value: Uint8Array<ArrayBuffer>) => void;
  const read = vi.fn(async (_attachment: MessageAttachment, _signal: AbortSignal) => Uint8Array.of(1, 2, 3));
  const card = render(<MessageAttachmentCard attachment={picture} read={read} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const dialog = within(await screen.findByRole('dialog', { name: picture.fileName }));
  read.mockImplementationOnce(() => new Promise((complete) => { resolve = complete; }));
  fireEvent.click(dialog.getByRole('button', { name: '下载原文件' }));
  card.rerender(<MessageAttachmentCard attachment={picture} />);
  expect(read.mock.calls[1][1].aborted).toBe(true);
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(screen.getByRole('group', { name: '图片附件' })).toHaveFocus();
  expect(urls.revoke).toHaveBeenCalledExactlyOnceWith('blob:attachment-fixture');
  await act(async () => { resolve(Uint8Array.of(1, 2, 3)); });
  expect(urls.create).toHaveBeenCalledOnce();
  expect(click).not.toHaveBeenCalled();
  expect(screen.getByText('当前版本暂不支持读取附件。')).toBeVisible();
});

it('should download the original from a working preview using a fresh read and leave the preview open on failure', async () => {
  const urls = objectUrls();
  urls.create.mockReturnValueOnce('blob:preview').mockReturnValueOnce('blob:original');
  const read = vi.fn(async () => Uint8Array.of(1, 2, 3));
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  render(<MessageAttachmentCard attachment={picture} read={read} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const dialog = within(await screen.findByRole('dialog', { name: picture.fileName }));
  const image = dialog.getByRole('img', { name: picture.fileName });
  const download = dialog.getByRole('button', { name: '下载原文件' });
  read.mockRejectedValueOnce(new Error('authorization expired'));
  fireEvent.click(download);
  expect(await dialog.findByRole('alert')).toHaveTextContent(`${picture.fileName}。暂时无法读取附件，请重试。`);
  expect(click).not.toHaveBeenCalled();
  expect(image).toBeVisible();
  fireEvent.click(download);
  await waitFor(() => expect(click).toHaveBeenCalledOnce());
  expect(read).toHaveBeenCalledTimes(3);
  expect(urls.create.mock.calls[1][0]).toMatchObject({ type: 'application/octet-stream', size: 3 });
  expect(image).toHaveAttribute('src', 'blob:preview');
  expect(dialog.queryByRole('alert')).toBeNull();
  expect(urls.revoke).not.toHaveBeenCalled();
});

it('should close a loaded preview and release its bytes if the gateway no longer authorizes the file', async () => {
  const urls = objectUrls();
  urls.create.mockReturnValueOnce('blob:old-download').mockReturnValueOnce('blob:group-preview');
  const read = vi.fn(async () => Uint8Array.of(1, 2, 3));
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  render(<MessageAttachmentCard attachment={picture} read={read} />);
  const opener = screen.getByRole('button', { name: '预览' });
  fireEvent.click(screen.getByRole('button', { name: '下载' }));
  await waitFor(() => expect(click).toHaveBeenCalledOnce());
  fireEvent.click(opener);
  const dialog = within(await screen.findByRole('dialog', { name: picture.fileName }));
  expect(dialog.getByRole('img')).toHaveAttribute('src', 'blob:group-preview');
  read.mockRejectedValueOnce(Object.assign(new Error('RPC error: 404 - ATTACHMENT_NOT_AVAILABLE'), { apiCode: 404 }));
  fireEvent.click(dialog.getByRole('button', { name: '下载原文件' }));

  expect(await screen.findByRole('alert')).toHaveTextContent('此附件当前不可读取。');
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(urls.revoke.mock.calls).toEqual(expect.arrayContaining([['blob:old-download'], ['blob:group-preview']]));
  expect(click).toHaveBeenCalledOnce();
  expect(opener).toHaveFocus();
});

it('should cancel a download from the viewer and ignore bytes arriving after cancellation', async () => {
  const urls = objectUrls();
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  let resolve!: (value: Uint8Array<ArrayBuffer>) => void;
  const read = vi.fn(async (_attachment: MessageAttachment, _signal: AbortSignal) => Uint8Array.of(1, 2, 3));
  render(<MessageAttachmentCard attachment={picture} read={read} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const dialog = within(await screen.findByRole('dialog', { name: picture.fileName }));
  const download = dialog.getByRole('button', { name: '下载原文件' });
  read.mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
  fireEvent.click(download);
  expect(download).toHaveAttribute('aria-disabled', 'true');
  expect(dialog.getByRole('status')).toHaveTextContent('正在读取附件');
  fireEvent.click(dialog.getByRole('button', { name: '取消读取' }));
  expect(read.mock.calls[1][1].aborted).toBe(true);
  expect(download).toHaveFocus();
  await act(async () => { resolve(Uint8Array.of(1, 2, 3)); });
  expect(click).not.toHaveBeenCalled();
  expect(urls.create).toHaveBeenCalledOnce();
  expect(dialog.getByRole('img', { name: picture.fileName })).toBeVisible();
});

it('should keep HTML download-only and force the blob to an inert binary type', async () => {
  const urls = objectUrls();
  const attachment = { ...picture, fileName: '活动文件.html', mimeType: 'text/html' };
  const read = vi.fn(async () => Uint8Array.of(1, 2, 3));
  let clicked: HTMLAnchorElement | undefined;
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { clicked = this; });
  const card = render(<MessageAttachmentCard attachment={attachment} read={read} />);
  expect(screen.queryByRole('button', { name: '预览' })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: '下载' }));
  await waitFor(() => expect(clicked?.download).toBe('活动文件.html'));
  expect(urls.create.mock.calls[0][0]).toMatchObject({ type: 'application/octet-stream', size: 3 });
  card.unmount();
  expect(urls.revoke).toHaveBeenCalledExactlyOnceWith('blob:attachment-fixture');
});

it('should finish a requested download without taking focus from the composer', async () => {
  const urls = objectUrls();
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  let resolve!: (value: Uint8Array<ArrayBuffer>) => void;
  const bytes = new Promise<Uint8Array<ArrayBuffer>>((complete) => { resolve = complete; });
  const read = vi.fn((_attachment: MessageAttachment, _signal: AbortSignal) => bytes);
  render(<>
    <MessageAttachmentCard attachment={picture} read={read} />
    <textarea aria-label="消息" />
  </>);
  const download = screen.getByRole('button', { name: '下载' });
  download.focus();
  fireEvent.click(download);
  const draft = screen.getByRole('textbox', { name: '消息' });
  draft.focus();
  expect(read.mock.calls[0][1].aborted).toBe(false);
  await act(async () => { resolve(Uint8Array.of(1, 2, 3)); });
  expect(click).toHaveBeenCalledOnce();
  expect(urls.create.mock.calls[0][0].type).toBe('application/octet-stream');
  expect(draft).toHaveFocus();
});

it('should move focus from the retiring cancel button to the failed download action so it can be retried', async () => {
  objectUrls();
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  let fail!: (reason: Error) => void;
  const read = vi.fn(async (): Promise<Uint8Array> => Uint8Array.of(1, 2, 3));
  read.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
  render(<MessageAttachmentCard attachment={picture} read={read} />);

  const download = screen.getByRole('button', { name: '下载' });
  fireEvent.click(download);
  screen.getByRole('button', { name: '取消读取' }).focus();
  await act(() => fail(new Error('temporary transfer error')));
  expect(screen.getByRole('alert')).toHaveTextContent('暂时无法读取附件，请重试。');
  expect(screen.queryByRole('button', { name: '取消读取' })).toBeNull();
  expect(download).toHaveFocus();

  fireEvent.click(download);
  await waitFor(() => expect(click).toHaveBeenCalledOnce());
  expect(screen.queryByRole('alert')).toBeNull();
});

it('should explain when this build only supports viewing attachment metadata', () => {
  render(<MessageAttachmentCard attachment={picture} />);
  expect(screen.getByText('当前版本暂不支持读取附件。')).toBeVisible();
  expect(screen.queryByRole('button', { name: /下载|预览/ })).toBeNull();
});

it('should revoke a failed preview and let the user request an authorized binary download inside the dialog', async () => {
  const urls = objectUrls();
  urls.create.mockReturnValueOnce('blob:failed-preview').mockReturnValueOnce('blob:original-file');
  const read = vi.fn(async () => Uint8Array.of(1, 2, 3));
  let clicked: HTMLAnchorElement | undefined;
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { clicked = this; });
  render(<MessageAttachmentCard attachment={picture} read={read} />);
  const opener = screen.getByRole('button', { name: '预览' });
  fireEvent.click(opener);
  const image = await screen.findByRole('img', { name: picture.fileName });
  fireEvent.error(image);

  const dialog = within(screen.getByRole('dialog', { name: picture.fileName }));
  expect(dialog.getByRole('alert')).toHaveTextContent('无法预览此附件。');
  expect(dialog.queryByRole('img')).toBeNull();
  expect(urls.revoke).toHaveBeenCalledExactlyOnceWith('blob:failed-preview');
  const download = dialog.getByRole('button', { name: '下载原文件' });
  expect(download).toHaveFocus();
  read.mockRejectedValueOnce(new Error('authorization expired'));
  fireEvent.click(download);
  expect(await dialog.findByText('暂时无法读取附件，请重试。')).toBeVisible();
  expect(clicked).toBeUndefined();
  fireEvent.click(download);
  await waitFor(() => expect(clicked?.download).toBe(picture.fileName));
  expect(urls.create.mock.calls[1][0]).toMatchObject({ type: 'application/octet-stream', size: 3 });
  expect(read).toHaveBeenCalledTimes(3);
  fireEvent.click(dialog.getByRole('button', { name: '关闭预览' }));
  expect(opener).toHaveFocus();
  expect(urls.revoke).toHaveBeenCalledExactlyOnceWith('blob:failed-preview');
});

it.each([
  { kind: 'audio', mimeType: 'audio/wav', fileName: '声音.wav' },
  { kind: 'video', mimeType: 'video/mp4', fileName: '短片.mp4' },
] as const)('should present native $kind controls only for a browser-supported format', async (media) => {
  objectUrls();
  const playable = vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('');
  const pause = vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
  const load = vi.spyOn(HTMLMediaElement.prototype, 'load').mockImplementation(() => {});
  const props = { attachment: { ...picture, ...media }, read: async () => Uint8Array.of(1, 2, 3) };
  const card = render(<MessageAttachmentCard {...props} />);
  expect(screen.queryByRole('button', { name: '预览' })).toBeNull();
  expect(screen.getByRole('button', { name: '下载' })).toBeEnabled();
  expect(screen.getByText('此浏览器无法预览该格式。')).toBeVisible();
  playable.mockReturnValue('maybe');
  card.rerender(<MessageAttachmentCard {...props} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const player = await screen.findByLabelText(media.fileName, { selector: media.kind });
  expect(player.tagName.toLowerCase()).toBe(media.kind);
  expect(player).toHaveAttribute('controls');
  fireEvent.click(screen.getByRole('button', { name: '关闭预览' }));
  expect(pause).toHaveBeenCalledOnce();
  expect(load).toHaveBeenCalledOnce();
  expect(player).not.toHaveAttribute('src');
});

it('should abort an abandoned attachment and ignore a response that arrives after leaving the conversation', async () => {
  const urls = objectUrls();
  let resolve!: (value: Uint8Array) => void;
  const read = vi.fn((_attachment: MessageAttachment, _signal: AbortSignal) => new Promise<Uint8Array>((done) => { resolve = done; }));
  const card = render(<MessageAttachmentCard attachment={picture} read={read} />);
  fireEvent.click(screen.getByRole('button', { name: '预览' }));
  const signal = read.mock.calls[0][1];
  card.unmount();
  expect(signal.aborted).toBe(true);
  await act(async () => { resolve(Uint8Array.of(1, 2, 3)); });
  expect(urls.create).not.toHaveBeenCalled();
});
