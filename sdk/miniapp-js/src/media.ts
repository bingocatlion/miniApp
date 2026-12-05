import { fromWire, record, type Fields } from './case.js'
import { deliverCallback, reportError } from './compat.js'
import { MpError, surfaceDisabled } from './errors.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'
import { cancelledError, createAbortableTask } from './task.js'

export interface ImageOptions {
  path: string; quality?: number; maxWidth?: number; maxHeight?: number; format?: 'jpeg' | 'png' | 'webp'
}
export interface VideoOptions {
  path: string; quality?: 'low' | 'medium' | 'high'; bitrateKbps?: number; maxResolution?: number
}
export interface TranscodeOptions {
  path: string; container: 'mp4'; videoCodec?: 'h264' | 'hevc'; audioCodec?: 'aac'
}
export interface ComposeOptions {
  timeline: Fields
  output: {
    container: 'mp4'
    resolution?: [number, number]
    fps?: number
    audioCodec?: 'aac' | 'none'
    audioMixPolicy?: 'none' | 'replace' | 'mix' | 'keep_original'
  }
}
export interface AnimationOptions { path?: string; stickerId?: string; format?: 'lottie' | 'apng' }
export interface AnimationAsset { assetId: string; width: number; height: number; frameRate: number; durationMs: number }
export interface StickerPack {
  packId: string; title: string; items: { id: string; thumbUrl: string; format: 'lottie' | 'apng' | 'webp' }[]
}

export type MediaTask = Promise<{ path: string }> & { readonly taskId: string | undefined; cancel(): void }
type Progress = (percent: number) => void
type Outcome = { path: string } | { error: MpError }

/** Rejects malformed or unsuccessful native media results with a fixed error. */
function mediaError(event: string, message: string, code = 1000): MpError {
  return new MpError({
    code, errMsg: `MPMedia.${event}:fail ${message}`,
    error_key: code === 1001 ? 'error.params.invalid' : 'error.general', retryable: false,
  })
}

/** Creates the media operations for the current launch. */
export function createMedia(runtime: SdkRuntime) {
  const frameRates = new Map<string, number>()

  /** Resolves video output using the host's task ID and terminal notification. */
  function start(event: 'compressVideo' | 'transcode' | 'compose', args: Fields, progress?: Progress): MediaTask {
    let taskId: string | undefined
    const task = createAbortableTask<{ path: string }>(`MPMedia.${event}`, async control => {
      const bridge = await runtime.requireBridge('MPMedia', event)
      control.check()
      const id = (await bridge.invoke('MPMedia', event, args)).taskId
      if (typeof id !== 'string' || !id) throw mediaError(event, 'invalid task response')
      taskId = id

      /** Cancels a native task that has already been assigned an ID. */
      const cancel = () => { void bridge.invoke('MPMedia', 'cancelTask', { taskId: id }).catch(reportError) }
      if (control.aborted) cancel()
      control.check()
      control.onAbort(cancel)

      let settled = false
      let resolve!: (outcome: Outcome) => void
      const terminal = new Promise<Outcome>(accept => { resolve = accept })
      /** Records the first terminal result, including an error from the task stream. */
      function finish(outcome: Outcome): void {
        if (settled) return
        settled = true
        resolve(outcome)
      }
      /** Interprets a status snapshot or a pushed task update. */
      function apply(status: Fields): void {
        if (settled || control.aborted || status.taskId !== id) return
        if (typeof status.progress === 'number') deliverCallback(progress, status.progress)
        if (status.status === 'completed') {
          finish(typeof status.outputPath === 'string' && status.outputPath ? { path: status.outputPath }
            : { error: mediaError(event, 'missing output path') })
        } else if (status.status === 'failed') {
          finish({ error: status.error ? MpError.from(status.error) : mediaError(event, 'task failed') })
        } else if (status.status === 'cancelled') {
          finish({ error: cancelledError(`MPMedia.${event}`) })
        }
      }

      const stop = await bridge.watch('MPMedia', { taskId: id }, packet => {
        if (packet.type === 'event' && packet.payload.kind === 'task') apply(packet.payload)
        if (packet.type === 'error') finish({ error: packet.error })
        if (packet.type === 'end') finish({ error: surfaceDisabled(`MPMedia.${event}`) })
      })
      try {
        control.check()
        control.onAbort(() => {
          stop()
          cancel()
          finish({ error: cancelledError(`MPMedia.${event}`) })
        })
        // The task may have reached a terminal state before its watch was installed.
        if (!settled) void bridge.invoke('MPMedia', 'getTask', { taskId: id }).then(apply, cause => finish({ error: MpError.from(cause) }))
        const outcome = await terminal
        if ('error' in outcome) throw outcome.error
        return outcome
      } finally {
        stop()
      }
    })
    return Object.defineProperties(task, {
      taskId: { enumerable: true, get: () => taskId },
      cancel: { value: () => task.abort() },
    }) as typeof task & MediaTask
  }

  return {
    /** Compresses an image in the host sandbox. */
    compressImage: (options: ImageOptions) =>
      runtime.invoke<{ path: string; width: number; height: number; size: number }>('MPMedia', 'compressImage', { quality: 0.8, ...options }),
    /** Starts a host video compression task. */
    compressVideo: ({ onProgress, ...args }: VideoOptions & { onProgress?: Progress }) => start('compressVideo', args, onProgress),
    /** Starts a host video transcode task. */
    transcode: ({ onProgress, ...args }: TranscodeOptions & { onProgress?: Progress }) => start('transcode', args, onProgress),
    /** Starts a composition using the protocol timeline and selected output settings. */
    compose: ({ timeline, output, onProgress }: ComposeOptions & { onProgress?: Progress }) => {
      const { container, resolution, fps, audioCodec, audioMixPolicy } = output
      const encodedOutput: Fields = { container }
      if (resolution) encodedOutput.resolution = { width: resolution[0], height: resolution[1] }
      if (fps !== undefined) encodedOutput.fps = fps
      if (audioCodec !== undefined) encodedOutput.audio_codec = audioCodec
      if (audioMixPolicy !== undefined) encodedOutput.audio_mix_policy = audioMixPolicy
      return start('compose', { timeline, output: encodedOutput }, onProgress)
    },
    /** Reads the device codec and maximum dimensions. */
    probe: () => runtime.invoke<{ videoEncode: string[]; maxResolution: { width: number; height: number }; ffmpeg: boolean }>('MPMedia', 'probe'),
    animation: {
      /** Loads a local animation or sticker and records its reported frame rate. */
      async load(options: AnimationOptions): Promise<AnimationAsset> {
        const asset = await runtime.invoke<AnimationAsset>('MPMedia', 'animationLoad', { ...options })
        frameRates.set(asset.assetId, asset.frameRate)
        return asset
      },
      /** Opens an animation player for an asset loaded by the host. */
      async createPlayer(assetId: string, options: { loop?: boolean; speed?: number } = {}) {
        const player = await runtime.invoke<{ playerId: string; frameRate?: number }>('MPMedia', 'animationCreatePlayer', { ...options, assetId })
        return createPlayer(runtime, player.playerId, player.frameRate ?? frameRates.get(assetId))
      },
    },
    sticker: {
      /** Lists sticker packs and converts public thumbnails and pack metadata. */
      async packs(options: { cursor?: string } = {}): Promise<{ items: StickerPack[]; nextCursor: string | null }> {
        const { items, nextCursor } = await runtime.invoke<{ items: Fields[]; nextCursor: string | null }>('MPMedia', 'stickerPacks', options)
        return { items: items.map(item => {
          const pack = fromWire('MPMedia.stickerPacks', item)
          const stickers = Array.isArray(pack.items) ? pack.items : []
          return { ...pack, items: stickers.map(entry => fromWire('MPMedia.stickerPacks', record(entry) ?? {})) } as unknown as StickerPack
        }), nextCursor }
      },
    },
  }
}

/** Binds controls to one animation player and converts time positions to frames. */
function createPlayer(runtime: SdkRuntime, playerId: string, frameRate?: number) {
  return {
    get playerId() { return playerId },
    /** Resumes playback. */
    async play(): Promise<void> { await runtime.invoke('MPMedia', 'play', { playerId }) },
    /** Pauses playback. */
    async pause(): Promise<void> { await runtime.invoke('MPMedia', 'pause', { playerId }) },
    /** Seeks to the frame containing the requested millisecond position. */
    async seek(ms: number): Promise<void> {
      const frame = Math.floor(ms * (frameRate ?? 0) / 1000)
      if (!frameRate || frameRate < 0 || !Number.isSafeInteger(frame) || frame < 0) throw mediaError('seek', 'invalid position', 1001)
      await runtime.invoke('MPMedia', 'seek', { playerId, frame })
    },
    /** Frees the animation player. */
    async release(): Promise<void> { await runtime.invoke('MPMedia', 'release', { playerId }) },
  }
}

export type AnimationPlayer = ReturnType<typeof createPlayer>

/** The media facade for the current mini-program launch. */
export const media = createMedia(sharedRuntime)
