#!/usr/bin/env node

/**
 * Optional real @ffmpeg/ffmpeg validation for the Web/WASM media adapter.
 *
 * Default runs skip so normal offline SDK checks do not download or bundle
 * ffmpeg.wasm. Set MP_RUN_REAL_FFMPEG_WASM=1 after installing the optional
 * packages to verify the adapter against the real runtime.
 */

const fs = require('fs/promises');
const path = require('path');

const ENABLED_VALUES = new Set(['1', 'true', 'yes', 'on']);

function enabled(value) {
  return ENABLED_VALUES.has(String(value || '').toLowerCase());
}

function optionalNumberFromEnv(name) {
  if (!process.env[name]) return undefined;
  const value = Number(process.env[name]);
  if (!Number.isFinite(value) || value < 0) {
    throw new Error(`${name} must be a finite non-negative number`);
  }
  return value;
}

function currentHeapBytes() {
  if (typeof process.memoryUsage !== 'function') return undefined;
  return process.memoryUsage().heapUsed;
}

function examplesDir() {
  return __dirname;
}

async function importMediaEngineExample() {
  const source = await fs.readFile(path.join(examplesDir(), 'media-engine-example.js'), 'utf8');
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
  return import(moduleUrl);
}

async function importOptionalPackage(name) {
  try {
    return await import(name);
  } catch (error) {
    throw new Error(
      `optional package ${name} is required for real ffmpeg.wasm validation. ` +
        `Install it in this example workspace, for example: npm install --no-save @ffmpeg/ffmpeg @ffmpeg/util. ` +
        `Original error: ${error.message}`,
    );
  }
}

function loadOptionsFromEnv() {
  const options = {};
  if (process.env.MP_FFMPEG_WASM_CORE_URL) {
    options.coreURL = process.env.MP_FFMPEG_WASM_CORE_URL;
  }
  if (process.env.MP_FFMPEG_WASM_WASM_URL) {
    options.wasmURL = process.env.MP_FFMPEG_WASM_WASM_URL;
  }
  if (process.env.MP_FFMPEG_WASM_WORKER_URL) {
    options.workerURL = process.env.MP_FFMPEG_WASM_WORKER_URL;
  }
  return options;
}

async function createModernFfmpegAdapter(ffmpegModule) {
  const FFmpeg = ffmpegModule.FFmpeg || ffmpegModule.default?.FFmpeg;
  if (typeof FFmpeg !== 'function') {
    return null;
  }

  const ffmpeg = new FFmpeg();
  await ffmpeg.load(loadOptionsFromEnv());
  return {
    async writeFile(name, bytes) {
      await ffmpeg.writeFile(name, bytes);
    },
    async exec(args) {
      await ffmpeg.exec(args);
    },
    async readFile(name) {
      return ffmpeg.readFile(name);
    },
  };
}

async function createLegacyFfmpegAdapter(ffmpegModule) {
  const createFFmpeg = ffmpegModule.createFFmpeg || ffmpegModule.default?.createFFmpeg;
  if (typeof createFFmpeg !== 'function') {
    return null;
  }

  const ffmpeg = createFFmpeg({ log: enabled(process.env.MP_FFMPEG_WASM_LOG) });
  await ffmpeg.load();
  return {
    async writeFile(name, bytes) {
      ffmpeg.FS('writeFile', name, bytes);
    },
    async exec(args) {
      await ffmpeg.run(...args);
    },
    async readFile(name) {
      return ffmpeg.FS('readFile', name);
    },
  };
}

async function createRealFfmpegAdapter() {
  const ffmpegModule = await importOptionalPackage('@ffmpeg/ffmpeg');
  const adapter =
    (await createModernFfmpegAdapter(ffmpegModule)) ||
    (await createLegacyFfmpegAdapter(ffmpegModule));
  if (!adapter) {
    throw new Error('@ffmpeg/ffmpeg API is unsupported: expected FFmpeg or createFFmpeg export');
  }
  return adapter;
}

function defaultInputPath() {
  return path.resolve(examplesDir(), '../../../demos/demos_video.mov');
}

async function run() {
  if (!enabled(process.env.MP_RUN_REAL_FFMPEG_WASM)) {
    console.log(
      'Skipping real @ffmpeg/ffmpeg validation. Set MP_RUN_REAL_FFMPEG_WASM=1 to run it.',
    );
    return { skipped: true };
  }

  const media = await importMediaEngineExample();
  const ffmpeg = await createRealFfmpegAdapter();
  const capabilityReport = media.createWebMediaEngineCapabilityReport({
    browser: {
      name: 'nodejs',
      version: process.version,
      webCodecs: {
        VideoDecoder: false,
        VideoEncoder: false,
        ImageDecoder: false,
      },
    },
    ffmpegWasm: {
      loaded: true,
      codecs: ['h264', 'aac'],
      containers: ['mp4'],
    },
  });
  media.validateWebMediaEngineCapabilityReport(capabilityReport, {
    requiredDecoders: ['h264'],
    requiredEncoders: ['h264'],
    requiredContainers: ['mp4'],
    requireFfmpegWasm: true,
  });
  const inputPath = process.env.MP_REAL_FFMPEG_INPUT || defaultInputPath();
  const inputBytes = await fs.readFile(inputPath);
  const outputStore = media.createInMemoryMediaOutputStore();
  const videoEditor = media.createFfmpegWasmVideoEditor({
    ffmpeg,
    outputStore,
    async getInputBytes(fileId) {
      if (fileId !== 'real-browser-video') {
        throw new Error(`unexpected input file id: ${fileId}`);
      }
      return inputBytes;
    },
  });

  const startedAt = Date.now();
  const heapBefore = currentHeapBytes();
  const result = await videoEditor({
    op: 'export_mp4',
    input: { kind: 'cached_file', file_id: 'real-browser-video' },
    options: { width: 160, duration_ms: 1000 },
  });
  const elapsedMs = Date.now() - startedAt;
  const heapAfter = currentHeapBytes();

  if (result.engine !== 'ffmpeg.wasm' || result.output.container !== 'mp4') {
    throw new Error(`unexpected ffmpeg.wasm result shape: ${JSON.stringify(result)}`);
  }
  if (!result.ffmpeg?.args?.includes('-movflags') || !result.ffmpeg.args.includes('+faststart')) {
    throw new Error(`ffmpeg.wasm export_mp4 args did not include faststart: ${result.ffmpeg?.args}`);
  }
  const outputBytes = outputStore.getOutput(result.output.local_path);
  if (!outputBytes || outputBytes.byteLength === 0) {
    throw new Error('ffmpeg.wasm output store did not receive exported bytes');
  }
  const peakHeapBytes =
    heapBefore === undefined && heapAfter === undefined
      ? undefined
      : Math.max(heapBefore || 0, heapAfter || 0);
  const metrics = media.assertWebMediaEngineRunMetrics(
    media.createWebMediaEngineRunMetrics({
      op: 'export_mp4',
      engine: 'ffmpeg.wasm',
      elapsed_ms: elapsedMs,
      output_bytes: outputBytes.byteLength,
      peak_heap_bytes: peakHeapBytes,
    }),
    {
      maxElapsedMs: optionalNumberFromEnv('MP_REAL_FFMPEG_MAX_ELAPSED_MS') || 120000,
      maxPeakHeapBytes:
        optionalNumberFromEnv('MP_REAL_FFMPEG_MAX_PEAK_HEAP_BYTES') || 1024 * 1024 * 1024,
      maxOutputBytes:
        optionalNumberFromEnv('MP_REAL_FFMPEG_MAX_OUTPUT_BYTES') || 32 * 1024 * 1024,
    },
  );

  console.log(
    `Real @ffmpeg/ffmpeg validation passed: ${result.output.local_path} ` +
      `(${outputBytes.byteLength} bytes, elapsed=${metrics.elapsed_ms}ms, ` +
      `peak_heap=${metrics.peak_heap_bytes || 'unknown'} bytes)`,
  );
  return { skipped: false, result, capabilityReport, metrics };
}

if (require.main === module) {
  run().catch((error) => {
    console.error(`Real @ffmpeg/ffmpeg validation failed: ${error.message}`);
    process.exit(1);
  });
}

module.exports = { run };
