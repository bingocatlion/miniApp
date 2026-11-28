import type { WxBridge } from './bridge.js'
import type { Fields } from './case.js'
import { createMiniProgramSdk } from './sdk.js'

export { fromWire, toWire } from './case.js'
export type { Callbacks } from './compat.js'
export type { Authorization, AuthorizeOptions, AuthorizeResult, LoginResult, Scope, Session, UserInfo } from './auth.js'
export { MpError, MpErrorCode } from './errors.js'
export type { MpCapability, MpEnv, MpModule, MpPlatform } from './sdk.js'
export type { StoreItem, StoreQuery } from './store.js'
export type { ImConnectionState, ImContent, ImDialog, ImMessage, ImPeer, ImSession } from './im.js'
export type { DownloadOptions, FileListItem, FileRecord, FileTask, LocalFile, Progress, UploadOptions } from './file.js'
export type { RequestOptions, RequestResult, RequestTask } from './request.js'
export type { P2pConnection, P2pPeer, P2pPeerEvent } from './p2p.js'
export type { AnimationAsset, AnimationOptions, AnimationPlayer, ComposeOptions, ImageOptions, MediaTask, StickerPack, TranscodeOptions, VideoOptions } from './media.js'

declare const wx: WxBridge | undefined
declare const __wxConfig: Fields | undefined

export const mp = createMiniProgramSdk(
  () => typeof wx === 'undefined' ? undefined : wx,
  () => typeof __wxConfig === 'undefined' ? undefined : __wxConfig,
)

export default mp
