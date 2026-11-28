import { auth, user } from './auth.js'
import { file } from './file.js'
import { im } from './im.js'
import { media } from './media.js'
import { p2p } from './p2p.js'
import { request } from './request.js'
import { sharedRuntime } from './runtime.js'
import { bindSdk } from './sdk.js'
import { store } from './store.js'
import { track } from './track.js'

export { fromWire, toWire } from './case.js'
export type { Callbacks } from './compat.js'
export type { Authorization, AuthorizeOptions, AuthorizeResult, LoginResult, Scope, Session, UserInfo } from './auth.js'
export { MpError, MpErrorCode } from './errors.js'
export type { MpCapability, MpEnv, MpModule, MpPlatform } from './runtime.js'
export type { StoreItem, StoreQuery } from './store.js'
export type { ImConnectionState, ImContent, ImDialog, ImMessage, ImPeer, ImSession } from './im.js'
export type { DownloadOptions, FileListItem, FileRecord, FileTask, LocalFile, Progress, UploadOptions } from './file.js'
export type { RequestOptions, RequestResult, RequestTask } from './request.js'
export type { P2pConnection, P2pPeer, P2pPeerEvent } from './p2p.js'
export type { AnimationAsset, AnimationOptions, AnimationPlayer, ComposeOptions, ImageOptions, MediaTask, StickerPack, TranscodeOptions, VideoOptions } from './media.js'

export const mp = bindSdk(sharedRuntime, { auth, user, file, im, media, p2p, request, store, track })

export default mp
