/**
 * Web/WASM media engine example for Custom Emoji rendering.
 *
 * The SDK owns the media task JSON protocol. The Web app owns the actual
 * browser media engine, such as ffmpeg.wasm or a WebCodecs-backed adapter.
 */

function assertString(value, name) {
  if (typeof value !== 'string' || value.trim() === '') {
    throw new Error(`${name} must be a non-empty string`);
  }
  return value;
}

function createFrameSequenceManifest(sourceFileId, frames, frameDurationMs = 33) {
  assertString(sourceFileId, 'sourceFileId');
  if (!Array.isArray(frames) || frames.length === 0) {
    throw new Error('frames must be a non-empty array');
  }
  return {
    file_id: `${sourceFileId}__webm_frame_sequence`,
    source_file_id: sourceFileId,
    frame_duration_ms: Math.max(1, Number(frameDurationMs) || 33),
    frames,
  };
}

function normalizeBytes(value, name) {
  if (value instanceof Uint8Array) {
    return value;
  }
  if (value instanceof ArrayBuffer) {
    return new Uint8Array(value);
  }
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  throw new Error(`${name} must be Uint8Array or ArrayBuffer`);
}

function mediaExtensionForOp(op, options = {}) {
  if (op === 'export_mp4') return 'mp4';
  if (op === 'export_webm') return 'webm';
  const container = options.container || 'mp4';
  if (container === 'm4v') return 'mp4';
  if (container === 'quicktime') return 'mov';
  if (['mp4', 'mov', 'webm', 'mkv'].includes(container)) return container;
  throw new Error(`unsupported media output container: ${container}`);
}

function mediaMimeForExtension(extension) {
  switch (extension) {
    case 'mp4':
      return 'video/mp4';
    case 'mov':
      return 'video/quicktime';
    case 'webm':
      return 'video/webm';
    case 'mkv':
      return 'video/x-matroska';
    default:
      return 'application/octet-stream';
  }
}

function assertMediaEditorOp(op) {
  if (!['trim', 'scale', 'transmux', 'transcode', 'export_mp4', 'export_webm'].includes(op)) {
    throw new Error(`unsupported media editor op: ${op}`);
  }
}

function normalizeStringList(value) {
  if (!Array.isArray(value)) return [];
  return Array.from(
    new Set(
      value
        .map((item) => String(item || '').trim().toLowerCase())
        .filter((item) => item.length > 0),
    ),
  );
}

function normalizeOptionalNumber(value, name) {
  if (value === undefined || value === null || value === '') return undefined;
  const number = Number(value);
  if (!Number.isFinite(number) || number < 0) {
    throw new Error(`${name} must be a finite non-negative number`);
  }
  return number;
}

function browserNameFromUserAgent(userAgent) {
  const ua = String(userAgent || '');
  if (/Firefox\//i.test(ua)) return 'firefox';
  if (/Edg\//i.test(ua)) return 'edge';
  if (/Chrome\//i.test(ua) || /Chromium\//i.test(ua)) return 'chromium';
  if (/Safari\//i.test(ua)) return 'safari';
  return 'unknown';
}

function browserVersionFromUserAgent(userAgent) {
  const ua = String(userAgent || '');
  const match =
    ua.match(/(?:Chrome|Chromium|Firefox|Version|Edg)\/([0-9.]+)/i) || ua.match(/Safari\/([0-9.]+)/i);
  return match ? match[1] : 'unknown';
}

function detectWebCodecs(input = {}) {
  const source = input.webCodecs || input.web_codecs || {};
  return {
    VideoDecoder: Boolean(source.VideoDecoder ?? source.video_decoder ?? globalThis.VideoDecoder),
    VideoEncoder: Boolean(source.VideoEncoder ?? source.video_encoder ?? globalThis.VideoEncoder),
    ImageDecoder: Boolean(source.ImageDecoder ?? source.image_decoder ?? globalThis.ImageDecoder),
    decoder_codecs: normalizeStringList(source.decoderCodecs || source.decoder_codecs || source.codecs),
    encoder_codecs: normalizeStringList(source.encoderCodecs || source.encoder_codecs || source.codecs),
  };
}

function collectCodecSet(report, role) {
  const codecSet = new Set();
  const webCodecs = report?.browser?.web_codecs || {};
  const ffmpegWasm = report?.ffmpeg_wasm || {};
  const sourceLists =
    role === 'encoder'
      ? [webCodecs.encoder_codecs, ffmpegWasm.encoder_codecs, ffmpegWasm.codecs]
      : [webCodecs.decoder_codecs, ffmpegWasm.decoder_codecs, ffmpegWasm.codecs];
  for (const sourceList of sourceLists) {
    for (const codec of normalizeStringList(sourceList)) {
      codecSet.add(codec);
    }
  }
  return codecSet;
}

function collectContainerSet(report) {
  return new Set(normalizeStringList(report?.ffmpeg_wasm?.containers));
}

function assertRequiredValues(available, required, label) {
  for (const value of normalizeStringList(required)) {
    if (!available.has(value)) {
      throw new Error(`missing ${label}: ${value}`);
    }
  }
}

export function createWebMediaEngineCapabilityReport(input = {}) {
  const userAgent = input.browser?.userAgent || input.browser?.user_agent || globalThis.navigator?.userAgent || '';
  const browser = input.browser || {};
  const ffmpegWasm = input.ffmpegWasm || input.ffmpeg_wasm || {};
  const webCodecs = detectWebCodecs(browser);

  return {
    generated_at_ms: Date.now(),
    browser: {
      name: String(browser.name || browserNameFromUserAgent(userAgent)).toLowerCase(),
      version: String(browser.version || browserVersionFromUserAgent(userAgent)),
      user_agent: userAgent || undefined,
      cross_origin_isolated: Boolean(
        browser.crossOriginIsolated ?? browser.cross_origin_isolated ?? globalThis.crossOriginIsolated,
      ),
      web_codecs: webCodecs,
    },
    ffmpeg_wasm: {
      loaded: Boolean(ffmpegWasm.loaded),
      core_version: ffmpegWasm.coreVersion || ffmpegWasm.core_version || null,
      codecs: normalizeStringList(ffmpegWasm.codecs),
      decoder_codecs: normalizeStringList(ffmpegWasm.decoderCodecs || ffmpegWasm.decoder_codecs),
      encoder_codecs: normalizeStringList(ffmpegWasm.encoderCodecs || ffmpegWasm.encoder_codecs),
      containers: normalizeStringList(ffmpegWasm.containers),
    },
  };
}

export function validateWebMediaEngineCapabilityReport(report, requirements = {}) {
  if (!report || typeof report !== 'object') {
    throw new Error('capability report must be an object');
  }
  assertRequiredValues(
    collectCodecSet(report, 'decoder'),
    requirements.requiredDecoders || requirements.required_decoders,
    'decoder codec',
  );
  assertRequiredValues(
    collectCodecSet(report, 'encoder'),
    requirements.requiredEncoders || requirements.required_encoders,
    'encoder codec',
  );
  assertRequiredValues(
    collectContainerSet(report),
    requirements.requiredContainers || requirements.required_containers,
    'container',
  );
  if (requirements.requireWebCodecsDecoder && !report.browser?.web_codecs?.VideoDecoder) {
    throw new Error('WebCodecs VideoDecoder is required but unavailable');
  }
  if (requirements.requireWebCodecsEncoder && !report.browser?.web_codecs?.VideoEncoder) {
    throw new Error('WebCodecs VideoEncoder is required but unavailable');
  }
  if (requirements.requireFfmpegWasm && !report.ffmpeg_wasm?.loaded) {
    throw new Error('ffmpeg.wasm is required but not loaded');
  }
  return report;
}

export function createWebMediaEngineRunMetrics(input = {}) {
  return {
    op: assertString(input.op, 'op'),
    engine: assertString(input.engine, 'engine'),
    requested_time_ms: normalizeOptionalNumber(
      input.requested_time_ms ?? input.requestedTimeMs,
      'requested_time_ms',
    ),
    actual_time_ms: normalizeOptionalNumber(input.actual_time_ms ?? input.actualTimeMs, 'actual_time_ms'),
    elapsed_ms: normalizeOptionalNumber(input.elapsed_ms ?? input.elapsedMs, 'elapsed_ms'),
    output_bytes: normalizeOptionalNumber(input.output_bytes ?? input.outputBytes, 'output_bytes'),
    peak_heap_bytes: normalizeOptionalNumber(
      input.peak_heap_bytes ?? input.peakHeapBytes,
      'peak_heap_bytes',
    ),
  };
}

export function assertWebMediaEngineRunMetrics(metrics, limits = {}) {
  const normalized = createWebMediaEngineRunMetrics(metrics);
  const maxElapsedMs = normalizeOptionalNumber(limits.maxElapsedMs ?? limits.max_elapsed_ms, 'maxElapsedMs');
  const maxPeakHeapBytes = normalizeOptionalNumber(
    limits.maxPeakHeapBytes ?? limits.max_peak_heap_bytes,
    'maxPeakHeapBytes',
  );
  const maxOutputBytes = normalizeOptionalNumber(
    limits.maxOutputBytes ?? limits.max_output_bytes,
    'maxOutputBytes',
  );
  const timeToleranceMs = normalizeOptionalNumber(
    limits.timeToleranceMs ?? limits.time_tolerance_ms,
    'timeToleranceMs',
  );

  if (maxElapsedMs !== undefined && normalized.elapsed_ms !== undefined && normalized.elapsed_ms > maxElapsedMs) {
    throw new Error(`elapsed_ms ${normalized.elapsed_ms} exceeds maxElapsedMs ${maxElapsedMs}`);
  }
  if (
    maxPeakHeapBytes !== undefined &&
    normalized.peak_heap_bytes !== undefined &&
    normalized.peak_heap_bytes > maxPeakHeapBytes
  ) {
    throw new Error(
      `peak_heap_bytes ${normalized.peak_heap_bytes} exceeds maxPeakHeapBytes ${maxPeakHeapBytes}`,
    );
  }
  if (
    maxOutputBytes !== undefined &&
    normalized.output_bytes !== undefined &&
    normalized.output_bytes > maxOutputBytes
  ) {
    throw new Error(`output_bytes ${normalized.output_bytes} exceeds maxOutputBytes ${maxOutputBytes}`);
  }
  if (
    timeToleranceMs !== undefined &&
    normalized.requested_time_ms !== undefined &&
    normalized.actual_time_ms !== undefined
  ) {
    const drift = Math.abs(normalized.actual_time_ms - normalized.requested_time_ms);
    if (drift > timeToleranceMs) {
      throw new Error(
        `actual_time_ms drift ${drift}ms exceeds timeToleranceMs ${timeToleranceMs}ms`,
      );
    }
  }
  return normalized;
}

function pushScaleArgs(args, options = {}) {
  const width = Math.max(0, Number(options.width) || 0);
  const height = Math.max(0, Number(options.height) || 0);
  if (!width && !height) return;
  if (width > 7680 || height > 4320) {
    throw new Error(`scale target is too large: ${width}x${height}`);
  }
  const w = width ? String(Math.max(2, width - (width % 2))) : '-2';
  const h = height ? String(Math.max(2, height - (height % 2))) : '-2';
  args.push('-vf', `scale=${w}:${h}`);
}

function pushVideoCodecArgs(args, codec) {
  const normalized =
    codec === 'vp9' || codec === 'libvpx-vp9'
      ? 'libvpx-vp9'
      : codec === 'copy'
        ? 'copy'
        : 'libx264';
  args.push('-c:v', normalized);
  if (normalized === 'libx264') {
    args.push('-pix_fmt', 'yuv420p', '-preset', 'veryfast');
  }
}

function pushAudioCodecArgs(args, codec) {
  const normalized =
    codec === 'opus' || codec === 'libopus' ? 'libopus' : codec === 'copy' ? 'copy' : 'aac';
  args.push('-c:a', normalized);
}

function createMediaEditorFfmpegArgs(request, inputName, outputName) {
  const op = assertString(request?.op, 'op');
  assertMediaEditorOp(op);
  const options = request.options || {};
  const args = ['-hide_banner', '-loglevel', 'error'];
  if (Number.isFinite(Number(options.start_ms))) {
    args.push('-ss', (Number(options.start_ms) / 1000).toFixed(3));
  }
  args.push('-i', inputName);
  if (Number.isFinite(Number(options.duration_ms))) {
    args.push('-t', (Math.max(1, Number(options.duration_ms)) / 1000).toFixed(3));
  }

  switch (op) {
    case 'trim':
    case 'transmux':
      args.push('-map', '0', '-c', 'copy');
      break;
    case 'scale':
      pushScaleArgs(args, options);
      pushVideoCodecArgs(args, 'h264');
      pushAudioCodecArgs(args, 'aac');
      break;
    case 'transcode':
      pushScaleArgs(args, options);
      pushVideoCodecArgs(args, options.video_codec || 'h264');
      pushAudioCodecArgs(args, options.audio_codec || 'aac');
      break;
    case 'export_mp4':
      pushScaleArgs(args, options);
      pushVideoCodecArgs(args, 'h264');
      pushAudioCodecArgs(args, 'aac');
      args.push('-movflags', '+faststart');
      break;
    case 'export_webm':
      pushScaleArgs(args, options);
      pushVideoCodecArgs(args, 'vp9');
      pushAudioCodecArgs(args, 'opus');
      break;
    default:
      throw new Error(`unsupported media editor op: ${op}`);
  }
  args.push('-y', outputName);
  return args;
}

export function createInMemoryMediaFrameStore() {
  const frames = new Map();
  return {
    async putFrame(sourceFileId, frameName, bytes) {
      const fileId = assertString(sourceFileId, 'sourceFileId');
      const name = assertString(frameName, 'frameName');
      const key = `memory://media/${encodeURIComponent(fileId)}/${encodeURIComponent(name)}`;
      frames.set(key, normalizeBytes(bytes, 'bytes'));
      return key;
    },
    getFrame(uri) {
      return frames.get(uri) || null;
    },
    listFrames() {
      return Array.from(frames.keys());
    },
    clear() {
      frames.clear();
    },
  };
}

export function createObjectUrlMediaFrameStore(options = {}) {
  const mimeType = options.mimeType || 'image/png';
  const urls = new Map();
  const createObjectURL =
    options.createObjectURL ||
    ((blob) => {
      if (!globalThis.URL || typeof globalThis.URL.createObjectURL !== 'function') {
        throw new Error('URL.createObjectURL is not available in this environment');
      }
      return globalThis.URL.createObjectURL(blob);
    });
  const revokeObjectURL =
    options.revokeObjectURL ||
    ((url) => {
      if (globalThis.URL && typeof globalThis.URL.revokeObjectURL === 'function') {
        globalThis.URL.revokeObjectURL(url);
      }
    });

  return {
    async putFrame(sourceFileId, frameName, bytes) {
      const fileId = assertString(sourceFileId, 'sourceFileId');
      const name = assertString(frameName, 'frameName');
      const key = `${fileId}/${name}`;
      if (urls.has(key)) {
        revokeObjectURL(urls.get(key));
      }
      const blob = new Blob([normalizeBytes(bytes, 'bytes')], { type: mimeType });
      const url = createObjectURL(blob);
      urls.set(key, url);
      return url;
    },
    revokeFrame(sourceFileId, frameName) {
      const key = `${assertString(sourceFileId, 'sourceFileId')}/${assertString(frameName, 'frameName')}`;
      const url = urls.get(key);
      if (url) {
        revokeObjectURL(url);
        urls.delete(key);
      }
    },
    revokeAll() {
      for (const url of urls.values()) {
        revokeObjectURL(url);
      }
      urls.clear();
    },
    listFrames() {
      return Array.from(urls.values());
    },
  };
}

export function createInMemoryMediaOutputStore() {
  const outputs = new Map();
  return {
    async putOutput(outputId, bytes) {
      const id = assertString(outputId, 'outputId');
      const key = `memory://media-output/${encodeURIComponent(id)}`;
      outputs.set(key, normalizeBytes(bytes, 'bytes'));
      return key;
    },
    getOutput(uri) {
      return outputs.get(uri) || null;
    },
    listOutputs() {
      return Array.from(outputs.keys());
    },
    clear() {
      outputs.clear();
    },
  };
}

function sanitizeOutputFileName(outputId) {
  return assertString(outputId, 'outputId').replace(/[^A-Za-z0-9._-]/g, '_');
}

async function readBytesFromBlobLike(blobLike) {
  if (blobLike instanceof Uint8Array || blobLike instanceof ArrayBuffer || ArrayBuffer.isView(blobLike)) {
    return normalizeBytes(blobLike, 'output bytes');
  }
  if (blobLike && typeof blobLike.arrayBuffer === 'function') {
    return new Uint8Array(await blobLike.arrayBuffer());
  }
  throw new Error('OPFS file handle returned an unreadable file object');
}

export function createOpfsMediaOutputStore(options = {}) {
  const directoryName = options.directoryName || 'mp-media-output';
  const rootDirectory = options.rootDirectory;
  const outputs = new Map();

  async function getRootDirectory() {
    if (rootDirectory) return rootDirectory;
    if (!globalThis.navigator?.storage?.getDirectory) {
      throw new Error('OPFS navigator.storage.getDirectory() is not available');
    }
    return globalThis.navigator.storage.getDirectory();
  }

  async function getOutputDirectory() {
    const root = await getRootDirectory();
    if (directoryName === '' || directoryName === '.') {
      return root;
    }
    if (typeof root.getDirectoryHandle !== 'function') {
      throw new Error('OPFS root directory handle is missing getDirectoryHandle()');
    }
    return root.getDirectoryHandle(directoryName, { create: true });
  }

  async function getOutputHandle(fileName, create) {
    const directory = await getOutputDirectory();
    if (typeof directory.getFileHandle !== 'function') {
      throw new Error('OPFS output directory handle is missing getFileHandle()');
    }
    return directory.getFileHandle(fileName, { create });
  }

  return {
    async putOutput(outputId, bytes, metadata = {}) {
      const id = assertString(outputId, 'outputId');
      const fileName = sanitizeOutputFileName(id);
      const normalized = normalizeBytes(bytes, 'bytes');
      const handle = await getOutputHandle(fileName, true);
      if (typeof handle.createWritable !== 'function') {
        throw new Error('OPFS file handle is missing createWritable()');
      }
      const writable = await handle.createWritable();
      await writable.write(normalized);
      await writable.close();
      const uri = `opfs://media-output/${encodeURIComponent(fileName)}`;
      outputs.set(uri, {
        fileName,
        mimeType: metadata.mimeType || 'application/octet-stream',
        size: normalized.byteLength,
      });
      return uri;
    },
    async getOutputBytes(uri) {
      const entry = outputs.get(assertString(uri, 'uri'));
      if (!entry) return null;
      const handle = await getOutputHandle(entry.fileName, false);
      if (typeof handle.getFile !== 'function') {
        throw new Error('OPFS file handle is missing getFile()');
      }
      return readBytesFromBlobLike(await handle.getFile());
    },
    listOutputs() {
      return Array.from(outputs.keys());
    },
    async clear() {
      const directory = await getOutputDirectory();
      if (typeof directory.removeEntry === 'function') {
        for (const entry of outputs.values()) {
          await directory.removeEntry(entry.fileName).catch(() => {});
        }
      }
      outputs.clear();
    },
  };
}

export function createFfmpegWasmVideoEditor(options) {
  const ffmpeg = options?.ffmpeg;
  const getInputBytes = options?.getInputBytes;
  const outputStore = options?.outputStore || createInMemoryMediaOutputStore();
  const workDir = options?.workDir || '/mp-media';

  if (!ffmpeg || typeof ffmpeg.writeFile !== 'function' || typeof ffmpeg.exec !== 'function') {
    throw new Error('ffmpeg with writeFile and exec methods is required');
  }
  if (typeof getInputBytes !== 'function') {
    throw new Error('getInputBytes(fileId) is required');
  }
  if (typeof outputStore.putOutput !== 'function') {
    throw new Error('outputStore.putOutput(outputId, bytes) is required');
  }

  return async function runVideoEditorTask(request) {
    const op = assertString(request?.op, 'op');
    assertMediaEditorOp(op);
    const fileId = assertString(request?.input?.file_id, 'input.file_id');
    const extension = mediaExtensionForOp(op, request.options || {});
    const inputName = `${workDir}/${fileId}`;
    const outputId = `${fileId}__${op}_${Date.now()}_${extension}`;
    const outputName = `${workDir}/${outputId}.${extension}`;
    const inputBytes = normalizeBytes(await getInputBytes(fileId), 'input bytes');

    await ffmpeg.writeFile(inputName, inputBytes);
    const args = createMediaEditorFfmpegArgs(request, inputName, outputName);
    await ffmpeg.exec(args);
    const outputBytes = normalizeBytes(await ffmpeg.readFile(outputName), 'output bytes');
    const outputLocalPath = await outputStore.putOutput(outputId, outputBytes, {
      mimeType: mediaMimeForExtension(extension),
    });

    return {
      engine: 'ffmpeg.wasm',
      op,
      input: {
        kind: 'cached_file',
        file_id: fileId,
      },
      output: {
        kind: 'virtual_file',
        file_id: outputId,
        local_path: outputLocalPath,
        container: extension,
        size_bytes: outputBytes.byteLength,
        mime_type: mediaMimeForExtension(extension),
      },
      ffmpeg: {
        args,
      },
    };
  };
}

function firstVideoCompositionTrack(request) {
  const tracks = request?.timeline?.tracks;
  if (!Array.isArray(tracks) || tracks.length === 0) {
    throw new Error('composition timeline.tracks must contain a video track');
  }
  const track = tracks.find((item) => item?.kind === 'video') || tracks[0];
  if (track?.source?.kind !== 'cached_file') {
    throw new Error('composition video track source.kind must be cached_file');
  }
  return track;
}

function compositionOutputOptions(request) {
  const output = request?.output || {};
  const preset = output.resolution_preset || output.resolutionPreset;
  const options = {
    container: output.container || 'mp4',
  };
  if (output.width) options.width = Number(output.width);
  if (output.height) options.height = Number(output.height);
  if (!options.width && !options.height && typeof preset === 'string') {
    const match = preset.match(/^(\d+)[pP]$/);
    if (match) {
      options.height = Number(match[1]);
    }
  }
  if (output.duration_ms) options.duration_ms = Number(output.duration_ms);
  return options;
}

function bytesToBase64(bytes) {
  const normalized = normalizeBytes(bytes, 'output bytes');
  if (typeof Buffer !== 'undefined') {
    return Buffer.from(normalized).toString('base64');
  }
  let binary = '';
  for (const byte of normalized) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

async function readOutputBytesForResult(outputStore, outputLocalPath) {
  if (!outputStore) return null;
  if (typeof outputStore.getOutputBytes === 'function') {
    return outputStore.getOutputBytes(outputLocalPath);
  }
  if (typeof outputStore.getOutput === 'function') {
    return outputStore.getOutput(outputLocalPath);
  }
  return null;
}

export function createFfmpegWasmCompositionEngine(options) {
  const videoEditor = createFfmpegWasmVideoEditor(options);

  return {
    async composeMedia(requestJson) {
      const request = JSON.parse(assertString(requestJson, 'requestJson'));
      if (request.op !== 'compose' && request.op !== 'export_composition') {
        throw new Error(`unsupported composition op: ${request.op}`);
      }
      const videoTrack = firstVideoCompositionTrack(request);
      const videoFileId = assertString(videoTrack.source.file_id, 'timeline.tracks[].source.file_id');
      const editorResult = await videoEditor({
        op: 'export_mp4',
        input: {
          kind: 'cached_file',
          file_id: videoFileId,
        },
        options: compositionOutputOptions(request),
      });
      const outputBytes = await readOutputBytesForResult(
        options?.outputStore,
        editorResult.output.local_path,
      );
      const outputFileId =
        request?.output?.file_id || editorResult.output.file_id || `${videoFileId}__composition_export`;

      return JSON.stringify({
        engine: 'ffmpeg.wasm',
        op: request.op,
        output_file_id: outputFileId,
        output_local_path: editorResult.output.local_path,
        mime_type: editorResult.output.mime_type || 'video/mp4',
        output_bytes_base64: outputBytes ? bytesToBase64(outputBytes) : undefined,
        output: editorResult.output,
        ffmpeg: editorResult.ffmpeg,
      });
    },
  };
}

export function createFfmpegWasmFrameSequenceDecoder(options) {
  const ffmpeg = options?.ffmpeg;
  const getInputBytes = options?.getInputBytes;
  const frameStore = options?.frameStore || createInMemoryMediaFrameStore();
  const frameFileNames = options?.frameFileNames;
  const workDir = options?.workDir || '/mp-media';

  if (!ffmpeg || typeof ffmpeg.writeFile !== 'function' || typeof ffmpeg.exec !== 'function') {
    throw new Error('ffmpeg with writeFile and exec methods is required');
  }
  if (typeof getInputBytes !== 'function') {
    throw new Error('getInputBytes(fileId) is required');
  }
  if (typeof frameStore.putFrame !== 'function') {
    throw new Error('frameStore.putFrame(sourceFileId, frameName, bytes) is required');
  }

  return async function decodeWebmFrameSequence(request) {
    const fileId = assertString(request?.input?.file_id, 'input.file_id');
    const maxFrames = Math.max(1, Math.min(120, Number(request?.options?.max_frames) || 120));
    const frameDurationMs = Math.max(
      1,
      Number(request?.options?.fallback_frame_interval_ms) || 33,
    );
    const inputName = `${workDir}/${fileId}.webm`;
    const outputDir = `${workDir}/${fileId}`;
    const outputPattern = `${outputDir}/frame_%06d.png`;
    const inputBytes = normalizeBytes(await getInputBytes(fileId), 'input bytes');

    await ffmpeg.writeFile(inputName, inputBytes);
    await ffmpeg.exec([
      '-hide_banner',
      '-loglevel',
      'error',
      '-i',
      inputName,
      '-frames:v',
      String(maxFrames),
      outputPattern,
    ]);

    const names =
      frameFileNames ||
      Array.from({ length: maxFrames }, (_, index) => `frame_${String(index + 1).padStart(6, '0')}.png`);
    const frames = [];
    for (const name of names) {
      try {
        const bytes = await ffmpeg.readFile(`${outputDir}/${name}`);
        frames.push(await frameStore.putFrame(fileId, name, bytes));
      } catch (error) {
        if (frames.length === 0) {
          throw error;
        }
        break;
      }
    }

    return createFrameSequenceManifest(fileId, frames, frameDurationMs);
  };
}

export function createLazyFfmpegWasmMediaEngine(options) {
  if (!options || typeof options.loadFfmpeg !== 'function') {
    throw new Error('loadFfmpeg() is required');
  }

  let ffmpegPromise = null;
  let decoder = null;
  let videoEditor = null;

  async function getDecoder() {
    if (!ffmpegPromise) {
      ffmpegPromise = Promise.resolve(options.loadFfmpeg());
    }
    if (!decoder) {
      decoder = createFfmpegWasmFrameSequenceDecoder({
        ...options,
        ffmpeg: await ffmpegPromise,
      });
    }
    return decoder;
  }

  async function getVideoEditor() {
    if (!ffmpegPromise) {
      ffmpegPromise = Promise.resolve(options.loadFfmpeg());
    }
    if (!videoEditor) {
      videoEditor = createFfmpegWasmVideoEditor({
        ...options,
        ffmpeg: await ffmpegPromise,
      });
    }
    return videoEditor;
  }

  return async function lazyFfmpegWasmMediaEngine(requestJson) {
    const request = JSON.parse(assertString(requestJson, 'requestJson'));
    if (request.op === 'probe') {
      await getDecoder();
      return JSON.stringify({
        engine: 'wasm-js-media-engine',
        stream_count: 1,
        streams: [{ type: 'video', codec_name: 'vp9' }],
      });
    }
    if (request.op === 'decode_webm_frame_sequence' || request.op === 'extract_frame_sequence') {
      const activeDecoder = await getDecoder();
      return JSON.stringify(await activeDecoder(request));
    }
    if (['trim', 'scale', 'transmux', 'transcode', 'export_mp4', 'export_webm'].includes(request.op)) {
      const activeVideoEditor = await getVideoEditor();
      return JSON.stringify(await activeVideoEditor(request));
    }
    throw new Error(`unsupported media op: ${request.op}`);
  };
}

async function defaultDecodeWebmFrameSequence(request) {
  const fileId = assertString(request?.input?.file_id, 'input.file_id');
  const maxFrames = Math.max(1, Math.min(120, Number(request?.options?.max_frames) || 120));

  if (!globalThis.VideoDecoder) {
    throw new Error(
      'WebCodecs VideoDecoder is not available; register an ffmpeg.wasm backed decoder instead',
    );
  }

  throw new Error(
    `WebCodecs demux/decode adapter is app-provided; expected to decode ${fileId} with max_frames=${maxFrames}`,
  );
}

export function createCustomEmojiMediaEngine(options = {}) {
  const decodeWebmFrameSequence =
    options.decodeWebmFrameSequence || defaultDecodeWebmFrameSequence;
  const decodeWebmFirstFramePng =
    options.decodeWebmFirstFramePng || (async (request) => {
      const manifest = await decodeWebmFrameSequence({
        ...request,
        options: { ...(request.options || {}), max_frames: 1 },
      });
      return {
        file_id: `${request.input.file_id}__webm_first_frame_png`,
        source_file_id: request.input.file_id,
        output_local_path: manifest.frames[0],
      };
    });

  return async function customEmojiMediaEngine(requestJson) {
    const request = JSON.parse(assertString(requestJson, 'requestJson'));
    switch (request.op) {
      case 'decode_webm_frame_sequence':
      case 'extract_frame_sequence':
        return JSON.stringify(await decodeWebmFrameSequence(request));
      case 'decode_webm_first_frame_png':
      case 'extract_thumbnail':
        return JSON.stringify(await decodeWebmFirstFramePng(request));
      case 'probe':
        return JSON.stringify({
          engine: 'wasm-js-media-engine',
          stream_count: 1,
          streams: [{ type: 'video', codec_name: 'vp9' }],
        });
      case 'trim':
      case 'scale':
      case 'transmux':
      case 'transcode':
      case 'export_mp4':
      case 'export_webm':
        if (typeof options.runVideoEditorTask !== 'function') {
          throw new Error('runVideoEditorTask(request) is required for video editor media ops');
        }
        return JSON.stringify(await options.runVideoEditorTask(request));
      default:
        throw new Error(`unsupported media op: ${request.op}`);
    }
  };
}

export function registerCustomEmojiMediaEngine(FileManager, options = {}) {
  if (!FileManager || typeof FileManager.register_media_engine !== 'function') {
    throw new Error('FileManager.register_media_engine is required');
  }
  const engine = createCustomEmojiMediaEngine(options);
  FileManager.register_media_engine(engine);
  return engine;
}

export function createCustomEmojiFrameSequenceManifest(sourceFileId, frames, frameDurationMs) {
  return createFrameSequenceManifest(sourceFileId, frames, frameDurationMs);
}

export default {
  createCustomEmojiMediaEngine,
  createFfmpegWasmFrameSequenceDecoder,
  createFfmpegWasmCompositionEngine,
  createFfmpegWasmVideoEditor,
  createLazyFfmpegWasmMediaEngine,
  registerCustomEmojiMediaEngine,
  createInMemoryMediaFrameStore,
  createInMemoryMediaOutputStore,
  createOpfsMediaOutputStore,
  createObjectUrlMediaFrameStore,
  createWebMediaEngineCapabilityReport,
  validateWebMediaEngineCapabilityReport,
  createWebMediaEngineRunMetrics,
  assertWebMediaEngineRunMetrics,
  createCustomEmojiFrameSequenceManifest,
};
