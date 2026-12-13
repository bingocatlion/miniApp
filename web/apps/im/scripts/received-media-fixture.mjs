import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import path from 'node:path';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

/** Uploads the exact media fixtures and verifies the two conversation scopes before returning readiness. */
export async function seedAttachmentMedia({ runtime, additional }, page, binary, listKeys, options) {
  const fixtures = await mediaFixtures(page, options);
  const proxy = await credentialProxy(runtime);
  try {
    const identities = [];
    for (const user of runtime.receipt.users) identities.push(await enroll(runtime, user));
    const receipt = await runProbe(binary, {
      auth_proxy: proxy.origin,
      gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
      app_ref: runtime.receipt.host_ref,
      operation: randomUUID(),
      storage_root: path.join(runtime.directory, 'native-received-media'),
      identities,
      receiving_media: fixtures,
    }, path.join(runtime.directory, 'gateway-cert.pem'), 'native-received-media');
    assert.match(receipt.group_id, /^[1-9][0-9]*$/);
    assert.equal(receipt.outsider_read_denied, 8);
    assert.equal(receipt.synchronized_messages, 8);
    assert.deepEqual(receipt.files, ['private', 'group'].flatMap((conversation) =>
      fixtures.map((file) => {
        const bytes = Buffer.from(file.bytes, 'base64');
        return { conversation, kind: file.kind, mime_type: file.mime_type,
          bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') };
      })));
    assert.equal(await additional.sql('SELECT count(*) FROM ab_im.im_messages WHERE attachment_id IS NOT NULL;'), '8');
    assert.equal((await listKeys()).length, 8);
    return { fixtures, receipt };
  } finally {
    await proxy.stop();
  }
}

/** Produces a PNG, browser-recorded video, audio, and a literal HTML attachment. */
export async function mediaFixtures(page, { audioSamples = 400, webm = false } = {}) {
  const { photo, video, audio } = await page.evaluate(async (webm) => {
    const canvas = document.createElement('canvas');
    canvas.width = 32;
    canvas.height = 32;
    const context = canvas.getContext('2d');
    const paint = (i) => {
      context.fillStyle = '#21453a';
      context.fillRect(0, 0, 32, 32);
      context.fillStyle = '#d6d874';
      context.fillRect(i * 2, 5, 12, 12);
    };
    paint(0);
    const png = canvas.toDataURL('image/png').split(',')[1];

    /** Records a short fixture with the browser's own container and codec. */
    async function record(stream, mimeType, { writeFrame, frameCount, frameIntervalMs }) {
      const recorder = new MediaRecorder(stream, { mimeType, videoBitsPerSecond: 64_000, audioBitsPerSecond: 24_000 });
      const chunks = [];
      const stopped = new Promise((resolve, reject) => {
        recorder.ondataavailable = ({ data }) => { if (data.size) chunks.push(data); };
        recorder.onstop = resolve;
        recorder.onerror = () => reject(new Error(`The browser failed to encode the ${mimeType} fixture`));
      });
      recorder.start();
      try {
        for (let i = 0; i < frameCount; i += 1) {
          await writeFrame(i);
          await new Promise((resolve) => setTimeout(resolve, frameIntervalMs));
        }
      } finally {
        if (recorder.state !== 'inactive') recorder.stop();
      }
      await stopped;
      const bytes = new Uint8Array(await new Blob(chunks).arrayBuffer());
      if (!bytes.length || bytes.length > 8_192) throw new Error(`${mimeType} fixture size is outside the native probe envelope`);
      return btoa(String.fromCharCode(...bytes));
    }

    const stream = canvas.captureStream(12);
    let video;
    try {
      video = await record(stream, webm ? 'video/webm;codecs=vp8' : 'video/mp4', {
        writeFrame: (i) => paint(i + 1), frameCount: 5, frameIntervalMs: 90,
      });
    } finally {
      stream.getTracks().forEach((track) => track.stop());
    }
    if (!webm) return { photo: png, video };

    // The Chromium recorder can encode PCM directly even when the host audio clock is stalled.
    const track = new MediaStreamTrackGenerator({ kind: 'audio' });
    const writer = track.writable.getWriter();
    const sampleRate = 48_000;
    const frameIntervalMs = 20;
    const samplesPerFrame = sampleRate * frameIntervalMs / 1000;
    const startTimestamp = Math.round(performance.now() * 1000);
    try {
      const audio = await record(new MediaStream([track]), 'audio/webm;codecs=opus', {
        frameCount: 20, frameIntervalMs,
        /** Writes one mono PCM frame of a test tone to the recorder's input. */
        writeFrame(index) {
          const startSample = index * samplesPerFrame;
          const data = Float32Array.from({ length: samplesPerFrame },
            (_, offset) => 0.25 * Math.sin((startSample + offset) * 2 * Math.PI * 440 / sampleRate));
          return writer.write(new AudioData({ data, format: 'f32-planar', sampleRate, numberOfChannels: 1,
            numberOfFrames: samplesPerFrame, timestamp: startTimestamp + index * frameIntervalMs * 1000 }));
        },
      });
      return { photo: png, video, audio };
    } finally {
      writer.releaseLock();
      track.stop();
    }
  }, webm);
  return [
    { kind: 'photo', filename: '照片.png', mime_type: 'image/png', bytes: photo },
    webm ? { kind: 'video', filename: '短片.webm', mime_type: 'video/webm', bytes: video }
      : { kind: 'video', filename: '短片.mp4', mime_type: 'video/mp4', bytes: video },
    webm ? { kind: 'audio', filename: '声音.webm', mime_type: 'audio/webm', bytes: audio }
      : { kind: 'audio', filename: '声音.wav', mime_type: 'audio/wav', bytes: wavBytes(audioSamples).toString('base64') },
    { kind: 'file', filename: '<img data-fixture=1>.html', mime_type: 'application/octet-stream',
      bytes: Buffer.from('<!doctype html><title>普通文件</title>').toString('base64') },
  ];
}

/** Encodes mono PCM samples at 8 kHz for the actual audio object. */
function wavBytes(samples) {
  const wave = Buffer.alloc(44 + samples * 2);
  wave.write('RIFF', 0);
  wave.writeUInt32LE(wave.length - 8, 4);
  wave.write('WAVEfmt ', 8);
  wave.writeUInt32LE(16, 16);
  wave.writeUInt16LE(1, 20);
  wave.writeUInt16LE(1, 22);
  wave.writeUInt32LE(8000, 24);
  wave.writeUInt32LE(16000, 28);
  wave.writeUInt16LE(2, 32);
  wave.writeUInt16LE(16, 34);
  wave.write('data', 36);
  wave.writeUInt32LE(samples * 2, 40);
  for (let i = 0; i < samples; i += 1) wave.writeInt16LE(Math.round(2_000 * Math.sin(i * Math.PI * 880 / 8_000)), 44 + i * 2);
  return wave;
}

/** Verifies native image decoding and restores the preview trigger after closing. */
export async function verifyReceivedImagePreview(page, card, filename, dimensions) {
  const trigger = card.getByRole('button', { name: '预览', exact: true });
  await trigger.click();
  const preview = page.getByRole('dialog', { name: filename, exact: true });
  const image = preview.getByRole('img', { name: filename, exact: true });
  const source = await image.evaluate(async (element) => {
    await element.decode();
    return { url: element.src, dimensions: [element.naturalWidth, element.naturalHeight] };
  });
  assert.match(source.url, /^blob:/);
  assert.deepEqual(source.dimensions, dimensions);
  await preview.getByRole('button', { name: '关闭预览', exact: true }).click();
  await preview.waitFor({ state: 'detached' });
  assert.equal(await trigger.evaluate((element) => element === document.activeElement), true);
  const released = await page.evaluate((url) => fetch(url).then(() => false, () => true), source.url);
  assert.equal(released, true, 'the image preview source must be released on close');
}

/** Checks the authenticated timeline and verifies that untrusted names are only text. */
export async function verifyReceivedMediaHistory(page, fixtures) {
  const history = page.getByRole('log', { name: '聊天记录' });
  const labels = { photo: '图片', video: '视频', audio: '音频', file: '文件' };
  for (const item of fixtures) {
    const card = history.getByRole('group', { name: `${labels[item.kind]}附件` });
    await card.getByText(item.filename, { exact: true }).waitFor();
    assert.equal(await card.count(), 1);
    assert.equal(await card.locator('img, audio, video, iframe, a').count(), 0);
  }
  assert.equal(await history.getByText('来自已提交消息的图片', { exact: true }).count(), 1);
  assert.equal(await history.getByRole('article', { name: '收到的消息' }).count(), 4);
}
