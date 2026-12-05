# @mp/miniapp-sdk：小程序侧 JS API 规范

> 对应架构文档 U 节小程序 API 列、V 节授权流程。npm 包 `@mp/miniapp-sdk`，运行在 dimina 逻辑层（QuickJS / JSC / Worker），内部只调用 `wx.extBridge` / `wx.extOnBridge`（不调用 `wx.extOffBridge`，R29）以及 `wx.getLaunchOptionsSync` / `wx.getAccountInfoSync`。桥协议见 `ext-bridge-protocol.md`。[新]

## 1. 包结构

```
@mp/miniapp-sdk/
├── package.json        "type":"module", "main":"dist/index.cjs", "module":"dist/index.mjs", "types":"dist/index.d.ts", "sideEffects":["./dist/wx-compat.*"]
├── src/
│   ├── index.ts        default export `mp`
│   ├── bridge.ts       invoke(module,event,data)（线上事件名 `<Module>.<event>`）/ watch·unwatch / 订阅多路分发 / __hello 握手 / __mp 信封（appId + `__mpt` 票据）
│   ├── case.ts         camelCase ⇄ snake_case（只转键，不转值）
│   ├── errors.ts       MpError
│   ├── compat.ts       promisify：Promise 与 success/fail/complete 双风格
│   ├── capability.ts   读 __wxConfig / app.json 的 ext.mpCapabilities；canIUse
│   ├── auth.ts user.ts file.ts media.ts store.ts request.ts im.ts p2p.ts track.ts
│   └── wx-compat.ts    替换 wx.login / getUserInfo / getUserProfile / authorize / checkSession / getSetting / openSetting
└── dist/               ES2017 目标（QuickJS 兼容），无 Node 内置依赖，gzip ≤ 18 KB
```

共享运行时的上限为 8 KiB gzip。核心加全部公共入口（含 `wx-compat`）的上限为 18 KiB。CI 对 ES 模块和 CommonJS 分别计算各产物的 gzip 大小，完整包按实际独立文件去重相加。

`import { file } from '@mp/miniapp-sdk/file'` 只加载文件接口和共享运行时。主入口和子路径引用同一个模块实例。dmcc 构建时作为 npm 依赖打包进小程序。

## 2. 初始化与能力声明

```json
// app.json
{
  "pages": ["pages/index/index"],
  "ext": {
    "mpCapabilities": ["file", "media", "store", "request", "im"],
    "mpScopes": ["openid", "profile", "file.write", "im.session"],
    "minDiminaVersion": "1.8.0",
    "minBridgeVersion": 1
  }
}
```

```ts
// app.js 第一行（可选：wx 兼容）
import '@mp/miniapp-sdk/wx-compat'
import mp from '@mp/miniapp-sdk'
App({ async onLaunch() { await mp.ready() } })   // 读 getLaunchOptionsSync().query.__mpt，握手 MPAuth.__hello；无 __mpt 或握手失败不抛，只把 mp.env.available=false
```

```ts
interface MpEnv {
  available: boolean            // 宿主是否注册了 MP* 模块
  bridgeVersion: number
  sdkVersion: string            // 宿主 SDK 版本
  platform: 'android' | 'ios' | 'harmony' | 'web' | 'desktop' | 'unknown'
  modules: MpModule[]
  capabilities: MpCapability[]  // 审核通过 ∩ 宿主已编译
}
type MpCapability = 'file' | 'media' | 'store' | 'request' | 'im' | 'p2p' | 'animation' | 'e2ee'
type MpModule = 'MPAuth' | 'MPFile' | 'MPMedia' | 'MPStore' | 'MPRequest' | 'MPUpdate' | 'MPIM' | 'MPP2P'

declare const mp: {
  ready(): Promise<MpEnv>
  readonly env: MpEnv
  canIUse(api: string): boolean          // 'file.upload'、'media.compressVideo'、'p2p'
  auth: MpAuth; user: MpUser; file: MpFile; media: MpMedia; store: MpStore
  request: MpRequestFn; im: MpIm; p2p: MpP2p; track: MpTrackFn
}
export default mp
```

一次启动只握手一次，并在握手后使用宿主和 JS 壳均支持的协议版本。每次发送都带上这次启动的 appId 和票据，以及新生成的 UUIDv7 请求 ID。QuickJS 有 Web Crypto 时以它生成请求 ID 的随机字节，其他环境可以用运行时随机数生成仅用于请求关联的 ID。

未完成握手时 `mp.env.platform` 为 `unknown`。Web 由宿主在启动时提供 `__mpa`，其他宿主从 `wx.getAccountInfoSync().miniProgram.appId` 读取 appId。`canIUse` 根据已接入的公共接口、宿主模块、审核策略和可用的应用声明判断当前能力，调用结果以宿主为准。

同一模块的逻辑订阅复用一条 `extOnBridge`，按 `sub` 和递增 `seq` 分派。收到 9015 时，JS 先取消旧 `sub`，再按原参数自动 `watch`。重建期间取消时，已经发出的 `watch` 若稍后成功，也会按返回的 `sub` 清理。`extOnBridge` 随小程序生命周期回收，全程无需 `extOffBridge`。

## 3. 调用风格与错误

所有异步方法同时支持两种风格（与 wx 一致）：

```ts
type Callbacks<T> = { success?: (res: T) => void; fail?: (err: MpError) => void; complete?: (r: T | MpError) => void }
// 传了 success/fail/complete 中任一 → 回调风格，返回值为 void（任务型方法返回 Task 句柄）
// 否则 → 返回 Promise<T>
```

```ts
export class MpError extends Error {
  readonly errCode: number      // = code
  readonly errMsg: string       // "MPFile.upload:fail capability not declared: file"
  readonly code: number         // error-codes.md / SDK 9000 段
  readonly errorKey: string     // "error.miniapp.capability"
  readonly requestId?: string
  readonly retryable: boolean
  readonly details?: Record<string, unknown>
  get isCancel(): boolean       // code === 9003
}
export const MpErrorCode = {
  CapabilityNotDeclared: 3004, OAuthConsentRequired: 3413, OAuthInvalidScope: 3412,
  OAuthDomainNotAllowed: 3416, FileQuotaExceeded: 3700, TenantQuotaExceeded: 1304,
  ImDisabled: 3800, DeviceLimitExceeded: 1206, TenantAccessDenied: 1302 /* 票据不符 */,
  NetworkUnreachable: 9001, Timeout: 9002, Cancelled: 9003, NotInitialized: 9010,
  AccountNotBound: 9011, SurfaceDisabled: 9012, BridgeEventUnknown: 9013, BridgeTooOld: 9014, EventOverflow: 9015, MediaUnsupported: 9016,
} as const
```

规则：JS 壳不重试（重试在原生 SDK 内按 R0–R4 完成）；`mp.env.available=false` 时所有方法 reject `9012`。9xxx 码全表见 `mp-sdk-core.md` §9。

回调风格先调用 `success` 或 `fail`，再将同一个结果交给 `complete`。应用回调自身抛出的错误或拒绝的 Promise 由宿主 `console.error` 报告，`complete` 仍按桥调用的原始结果执行。

参数改名（除大小写转换外，JS 壳显式改名，其余键只做 camelCase ⇄ snake_case）：`mp.auth.authorize` 的参数 `scope` → `scopes`；`request.header` → `headers`、`timeout` → `timeout_ms`；结果 `request.headers` → `header`（对齐 wx）。

## 4. mp.auth

```ts
type Scope = 'openid' | 'unionid' | 'profile' | 'phone' | 'email' | 'file.read' | 'file.write'
           | 'store.sync' | 'im.session' | 'p2p' | 'offline_access'
interface MpAuth {
  /** 授权码 + PKCE。code 60 秒一次性；codeVerifier 交给开发者服务器换 token。 */
  authorize(o: { scope: Scope[]; prompt?: 'none' | 'consent' } & Callbacks<AuthorizeResult>): Promise<AuthorizeResult>
  /** = authorize({scope:['openid']}) 静默；兼容 wx.login */
  login(o?: Callbacks<LoginResult>): Promise<LoginResult>
  getUserInfo(o?: { withScopes?: Scope[] } & Callbacks<UserInfo>): Promise<UserInfo>
  getSession(): Promise<Session>
  getAuthorizations(): Promise<Authorization[]>
  revokeAuthorization(id: string): Promise<void>
  /** 打开 SDK UI Kit 的"我的授权"页 */
  openAuthorizations(): Promise<{ changed: boolean }>
  onChange(cb: (e: { accountState: Session['accountState']; scopes: Scope[] }) => void): Unsubscribe
}
interface AuthorizeResult { code: string; codeVerifier: string; grantedScopes: Scope[]; expiresIn: number }
interface LoginResult { code: string; codeVerifier: string; expiresIn: number }
interface Session { openid: string; scopes: Scope[]; accountState: 'authenticated' | 'reauth_required' | 'unbound'; expiresAt: string }
interface UserInfo { openid: string; unionid?: string; nickname?: string; avatarUrl?: string; locale?: string; phoneNumber?: string; email?: string }
interface Authorization { id: string; scopes: Scope[]; grantedAt: string; lastUsedAt?: string }
type Unsubscribe = () => void
```

## 5. mp.user

`mp.user` 是 `mp.auth.getUserInfo` 的便捷层（桥上无 `MPUser` 模块，见桥协议 C3）：

```ts
interface MpUser {
  profile(): Promise<Pick<UserInfo, 'openid' | 'nickname' | 'avatarUrl' | 'locale'>>   // 需 profile，缺则自动 authorize
  phone(): Promise<{ phoneNumber: string }>                                              // 每次弹同意（V 节 phone 规则）
  email(): Promise<{ email: string }>
}
```

## 6. mp.file

```ts
interface MpFile {
  upload(o: { path: string; filename?: string; contentType?: string; sha256?: string
              onProgress?: (p: Progress) => void } & Callbacks<FileRecord>): Task<FileRecord>
  download(o: { fileId?: string; url?: string; to?: string; onProgress?: (p: Progress) => void } & Callbacks<LocalFile>): Task<LocalFile>
  cache(fileId: string): Promise<string | null>                    // 本地已缓存的虚拟路径
  query(o?: { cursor?: string; limit?: number }): Promise<{ items: FileRecord[]; nextCursor: string | null }>
  delete(fileId: string): Promise<void>                            // MPFile.delete → open.files.delete
  clearCache(o?: { olderThanSecs?: number }): Promise<{ freedBytes: number }>
}
interface Progress { transferred: number; total: number; percent: number }
interface FileRecord { fileId: string; size: number; sha256: string; url?: string; deduplicated: boolean }
interface LocalFile { path: string; size: number; fromCache: boolean }
/** Promise 兼容；abort() 走 MPFile.abort；与 wx UploadTask 的 abort/onProgressUpdate 同名方法 */
interface Task<T> extends Promise<T> {
  readonly taskId: string
  abort(): void
  onProgressUpdate(cb: (p: Progress) => void): void
  offProgressUpdate(cb?: (p: Progress) => void): void
}
```

实现：`taskId = 'ft_' + uuidv7`；先 `MPFile.watch({task_id})`（一次性调用，失败直接 reject），再 `MPFile.upload`；完成或失败后 `MPFile.unwatch({sub})`。从不调用 `wx.extOffBridge`（桥协议 §5）。

## 7. mp.media

```ts
interface MpMedia {
  compressImage(o: { path: string; quality?: number /*0–1，默认0.8*/; maxWidth?: number; maxHeight?: number; format?: 'jpeg'|'png'|'webp' }): Promise<{ path: string; width: number; height: number; size: number }>
  compressVideo(o: { path: string; quality?: 'low'|'medium'|'high'; bitrateKbps?: number; maxResolution?: number; onProgress?: (p: number) => void }): MediaTask
  transcode(o: { path: string; container: 'mp4'; videoCodec?: 'h264'|'hevc'; audioCodec?: 'aac'; onProgress?: (p: number) => void }): MediaTask
  compose(o: { timeline: CompositionTimeline; output: { container: 'mp4'; resolution?: [number, number]; fps?: number; audioCodec?: 'aac'|'none'; audioMixPolicy?: 'none'|'replace'|'mix'|'keep_original' }; onProgress?: (p: number) => void }): MediaTask
  probe(): Promise<{ videoEncode: string[]; maxResolution: { width: number; height: number }; ffmpeg: boolean }>
  animation: {
    load(o: { path?: string; stickerId?: string; format?: 'lottie'|'apng' }): Promise<{ assetId: string; width: number; height: number; frameRate: number; durationMs: number }>
    createPlayer(assetId: string, o?: { loop?: boolean; speed?: number }): Promise<AnimationPlayer>
  }
  sticker: {
    packs(o?: { cursor?: string }): Promise<{ items: StickerPack[]; nextCursor: string | null }>
  }
}
interface MediaTask extends Promise<{ path: string }> { readonly taskId: string | undefined; cancel(): void }
interface AnimationPlayer { readonly playerId: string; play(): Promise<void>; pause(): Promise<void>; seek(ms: number): Promise<void>; release(): Promise<void> }
interface StickerPack { packId: string; title: string; items: { id: string; thumbUrl: string; format: 'lottie'|'apng'|'webp' }[] }
type CompositionTimeline = Record<string, unknown>   // 结构见 mp-sdk-core media/composition.rs，TS 类型由生成器导出
```

渲染说明：动画帧由原生 `AnimationManager` 渲染；首版（P7，feature `animation`）`<mp-animation player-id>` 自定义组件采用逐帧 `canvas` 绘制（原生每帧经 `MPMedia.onEvent{kind:'frame'}` 推送 `frame_b64` RGBA 帧，≤ 30 fps、≤ 256×256，单帧低于桥 512 KB 上限），不依赖 dimina 原生组件槽位；原生同层渲染作为后续优化，不在 v1 范围。

`MediaTask.taskId` 在宿主接受任务后可用。提交期间取消时，若宿主随后返回任务 ID，SDK 会取消该任务并释放订阅。媒体结果由任务流提供，订阅建立后再读取一次宿主状态，覆盖订阅前已经完成的任务。`AnimationPlayer.seek(ms)` 按素材帧率定位到协议的帧编号。

配置沙箱解析器的 iOS 和 Android 宿主支持小程序压缩本地视频。返回的 `path` 指向当前应用临时目录中的 MP4。`onProgress` 当前报告运行前后的 0 和 100，终态区分成功、失败与取消。

```ts
const task = sdk.media.compressVideo({ path: selectedVirtualPath, quality: 'medium', maxResolution: 720 })
const { path: compressedVideo } = await task
```

显式转码使用同一种任务回执。`videoCodec` 默认 `h264`，音轨默认 AAC。设备编码能力不足时，Promise 按媒体错误码 9016 拒绝。

```ts
const { path: mp4 } = await sdk.media.transcode({ path: selectedVirtualPath, container: 'mp4', videoCodec: 'h264' })
```

`compose` 需要合成处理器以及应用的 `media`、`file` 能力和 `file.read` 授权。配置沙箱解析器的 iOS 和 Android Dimina 宿主自带处理器。使用上传后获得的文件引用填充 `source.file_id`。时间线内的字段沿用桥协议的下划线命名。成功结果返回当前应用临时目录中的 MP4 虚拟路径。 [宿主支持范围](bindings.md#swift-和-kotlin-的应用视频合成)

`audioMixPolicy` 默认是 `replace`，有外部音轨时用它替换原声。`mix` 保留原声并混合外部音轨。`keep_original` 只保留原声，`none` 移除音轨。`audioCodec: 'none'` 也可直接输出静音视频。

`output.fps` 可指定 1 至 240 的整数帧率，实际可用值取决于设备和输出画布。

```ts
const task = sdk.media.compose({
  timeline: {
    duration_ms: 1500,
    canvas: { width: 640, height: 360 },
    tracks: [{
      id: 'base', kind: 'video', source: { file_id: uploadedFileRef },
      time: { start_ms: 0, duration_ms: 1500, source_start_ms: 500 },
    }, {
      id: 'voice', kind: 'audio', source: { file_id: uploadedAudioRef },
      time: { start_ms: 200, duration_ms: 1000, source_start_ms: 100 },
      mix: { volume: 0.7, fade_in_ms: 100, fade_out_ms: 100 },
    }],
  },
  output: { container: 'mp4', resolution: [640, 360], fps: 29, audioMixPolicy: 'mix' },
})
const { path: composition } = await task
```

<a id="ios-图片图层"></a>

### 图片图层

在 iOS 或 Android 宿主上，把图片轨道加入 `timeline.tracks`。以下图层从输出视频第 300 毫秒开始显示，从画布右上方移到画布中央，完成移动后停留在中央。

```ts
const imageTrack = {
  id: 'logo', kind: 'image', source: { file_id: uploadedImageRef },
  time: { start_ms: 300, duration_ms: 1000 },
  transform: {
    center: { x: 0.8, y: 0.2 }, size: { width: 0.15, height: 0.15 },
    opacity: 0.8, z_index: 2,
  },
  keyframes: [
    { at_ms: 0, center: { x: 0.8, y: 0.2 }, interpolation: 'linear' },
    { at_ms: 400, center: { x: 0.5, y: 0.5 } },
  ],
}
```

<a id="android-tgs-动态素材"></a>

### TGS 动态素材

iOS 和 Android 宿主可将已上传的 TGS 素材作为图层。以下示例从素材第 120 毫秒开始播放一次，并沿用图片示例的图层变换。

```ts
const stickerTrack = {
  ...imageTrack,
  id: 'sticker', kind: 'tgs', source: { file_id: uploadedTgsRef },
  time: { start_ms: 300, duration_ms: 1000, source_start_ms: 120 },
  render: { loop: false, background: 'transparent' },
}
```

### WebM 动态素材

iOS 和 Android 宿主可使用已发布的 VP8 或 VP9 WebM 文件作为透明图层。通过平台文件接口上传时，`platform_settings.file_content_types` 需允许 `video/webm`。以下轨道沿用贴纸示例的素材偏移、位置和播放设置。

```ts
const webmTrack = {
  ...stickerTrack,
  id: 'webm-sticker', kind: 'webm', source: { file_id: uploadedWebmRef },
}
```

## 8. mp.store

```ts
interface MpStore {
  get<T = unknown>(key: string): Promise<T | undefined>
  set(key: string, value: unknown, o?: { ttlSecs?: number }): Promise<void>
  remove(key: string): Promise<void>
  query<T = unknown>(o: { prefix: string; limit?: number; cursor?: string }): Promise<{ items: { key: string; value: T; updatedAt: string }[]; nextCursor: string | null }>
  clear(): Promise<{ removed: number }>
  info(): Promise<{ keys: number; bytes: number; limitBytes: number }>
  sync(): Promise<{ pushed: number; pulled: number; conflicts: number }>   // 需 scope store.sync，否则 reject 3413
}
```

与 `wx.setStorage` 的区别：SDK Store 按 appId 隔离、宿主加密存储、可选云同步（`store.sync` scope）；`wx.setStorage` 仍可用，二者不互通。

## 9. mp.request

```ts
type MpRequestFn = <T = unknown>(o: {
  url: string; method?: 'GET'|'POST'|'PUT'|'PATCH'|'DELETE'; header?: Record<string, string>
  data?: unknown; dataType?: 'json'|'text'; timeout?: number; withToken?: boolean /*默认 true*/
} & Callbacks<RequestResult<T>>) => RequestTask<T>
interface RequestResult<T> { statusCode: number; header: Record<string, string>; data: T }
interface RequestTask<T> extends Promise<RequestResult<T>> { abort(): void }
```

- 白名单：开发者平台 `oauth_client.allowed_domains.request`；不在白名单 → `3416`。
- `withToken`：自动附带 SDK 自用的用户 token `Authorization: Bearer mpat_…`（`client_id=<app_id>.sdk`，经 `oauth.token.device` 换得，`aud=<app_id>.sdk`）；无 token 时 SDK 以 `prompt=none` 静默授权已同意的 scope；需要同意 → reject `3413`（小程序应先 `mp.auth.authorize`）；未绑定账号 → reject `9011`。该 token 与交给开发者服务器的 code 属不同 token 族（`services/mp-auth.md`）。
- 开发者服务器验证 token：`/oauth2/introspect` 或 JWKS（V 节）。

## 10. mp.im

```ts
interface MpIm {
  open(o: { type: 'support' | 'notify'; encryption?: 'none' | 'e2ee' }): Promise<ImSession>
  dialogs(o?: { cursor?: string; limit?: number }): Promise<{ items: ImDialog[]; nextCursor: string | null }>
  onConnection(cb: (s: 'connecting'|'online'|'degraded'|'offline') => void): Unsubscribe
  group: {   // feature im-group
    create(o: { title: string; members?: string[] /*openid*/ }): Promise<{ groupId: string }>
    invite(groupId: string, openids: string[]): Promise<void>
    leave(groupId: string): Promise<void>
    open(groupId: string): Promise<ImSession>
  }
}
interface ImSession {
  readonly sessionId: string
  send(c: { text?: string; fileId?: string; stickerId?: string }, o?: { clientMessageId?: string }): Promise<{ messageId: string; sentAt: string }>
  history(o?: { before?: string; limit?: number }): Promise<{ items: ImMessage[]; hasMore: boolean }>
  onMessage(cb: (m: ImMessage) => void): Unsubscribe
  markRead(upTo?: string): Promise<void>
  close(): Promise<void>
}
interface ImMessage { messageId: string; sessionId: string; sender: { kind: 'user'|'agent'|'system'; openid?: string; name?: string }; content: { text?: string; fileId?: string; stickerId?: string }; sentAt: string }
interface ImDialog { sessionId: string; type: 'support'|'notify'|'group'; unread: number; lastMessage?: ImMessage }
```

`clientMessageId` 缺省由 JS 壳生成 uuidv7，重试复用（`P-MSG-SEND`）。

`im.group.open(groupId)` 使用 `MPIM.groupOpen`。桥将其纳入独立的 `im-group` 门控，宿主核验成员资格后返回 `session_id`。后续会话调用使用平台签发的 ID。

## 11. mp.p2p（仅 Native）

```ts
interface MpP2p {
  discover(o?: { timeoutMs?: number }): Promise<{ peerId: string; displayName: string; sameUser: boolean }[]>
  connect(peerId: string): Promise<P2pConnection>
  onPeer(cb: (e: { kind: 'found'|'lost'; peerId: string }) => void): Unsubscribe
  mailbox: { sync(o?: { limit?: number }): Promise<{ received: number; pending: number }> }
}
interface P2pConnection {
  readonly connId: string; readonly encryption: 'e2ee'
  send(payload: unknown | { filePath: string }): Promise<{ delivery: 'sent' | 'queued' }>
  onMessage(cb: (payload: unknown) => void): Unsubscribe
  close(): Promise<void>
}
```

Web 端 `mp.canIUse('p2p') === false`，调用 reject `9012`。

## 12. mp.track

```ts
type MpTrackFn = (type: string, props?: Record<string, string | number | boolean>, o?: { scene?: number }) => void
// 立即返回；批量入原生离线队列（mp-sdk-core §10）；type 规则 ^[a-z][a-z0-9_.]{2,63}$；props ≤ 20 个键，值 ≤ 256 字符
mp.track.flush = (): Promise<{ sent: number }> => …
```

## 13. wx 兼容层

`import '@mp/miniapp-sdk/wx-compat'` 后（映射表见桥协议 §10）：

```ts
const original = { authorize: wx.authorize, getSetting: wx.getSetting }
wx.login = (opts = {}) => settle(mp.auth.login(), opts, r => ({ code: r.code, codeVerifier: r.codeVerifier, errMsg: 'login:ok' }))
wx.checkSession = (opts = {}) => settle(mp.auth.getSession().then(s => { if (s.accountState !== 'authenticated') throw sessionExpired() }), opts, () => ({ errMsg: 'checkSession:ok' }))
wx.getUserProfile = wx.getUserInfo = (opts = {}) => settle(mp.user.profile(), opts, u => ({
  userInfo: { nickName: u.nickname ?? '', avatarUrl: u.avatarUrl ?? '', language: u.locale ?? '' },
  rawData: JSON.stringify(u), signature: '', errMsg: 'getUserInfo:ok' }))
wx.authorize = (opts) => isPlatformScope(opts.scope)
  ? settle(mp.auth.authorize({ scope: [toScope(opts.scope)] }), opts, () => ({ errMsg: 'authorize:ok' }))
  : original.authorize(opts)
```

`settle` 同时支持回调与 Promise；错误时 `errMsg` 用 wx 习惯（`login:fail …`），附 `errCode`。`isPlatformScope`：`scope.mp.<scope>` 或 `scope.userInfo`（映射 `profile`）。

普通 Dimina 启动继续使用七个原方法，保留调用参数和回调。设备权限等非平台 scope 直接走原 `wx.authorize`。`getSetting` 保留原有设备权限和设置字段，并合入平台 scope。兼容入口与主 SDK 共用启动握手和 `MpError`，原 `wx.request` 保持可用。

## 14. 示例

```ts
import mp, { MpError, MpErrorCode } from '@mp/miniapp-sdk'

// 登录 + 开发者服务器建会话
const { code, codeVerifier } = await mp.auth.authorize({ scope: ['openid', 'profile', 'file.write'] })
await mp.request({ url: 'https://api.dev.com/session', method: 'POST', data: { code, codeVerifier }, withToken: false })

// 拍照压缩上传，带进度与取消
const small = await mp.media.compressImage({ path: tempFilePath, quality: 0.7 })
const task = mp.file.upload({ path: small.path, onProgress: p => this.setData({ pct: p.percent }) })
this.cancel = () => task.abort()
try {
  const rec = await task
  await mp.store.set('draft', { fileId: rec.fileId })
} catch (e) {
  if (e instanceof MpError && e.isCancel) return
  if (e instanceof MpError && e.code === MpErrorCode.CapabilityNotDeclared) wx.showToast({ title: '未声明文件能力' })
  else throw e
}

// 客服会话
const s = await mp.im.open({ type: 'support' })
const off = s.onMessage(m => this.append(m))
await s.send({ text: '你好' })

// 回调风格（wx 兼容）
mp.auth.login({ success: r => console.log(r.code), fail: e => console.error(e.errMsg) })
```

## 15. 测试

| 编号 | 内容 |
|---|---|
| JS-01 | 每个方法 Promise / 回调两种风格结果一致；回调风格不产生未处理 rejection |
| JS-02 | camelCase ⇄ snake_case 往返，值内对象键不被改写（`store.set` 的 value） |
| JS-03 | `mp.env.available=false`（无宿主 SDK 的普通 dimina）时所有方法 reject 9012，`wx-compat` 回退原实现 |
| JS-04 | 订阅多路分发：同一 module 两个 `onMessage` 均收到；全部取消后只发 `<Module>.unwatch`，从不调用 `extOffBridge` |
| JS-05 | QuickJS 运行 dist（无 `Proxy` 外的 ES2020 语法依赖），gzip 体积门禁 |
| JS-06 | `wx.login` → 开发者服务器 `code2session` 与 `oauth.token` 两路径 e2e |
| JS-07 | 无 `__mpt` 启动（普通 dimina 启动）→ `mp.env.available=false`；有票据时每次桥调用 `data.__mp.ticket` 等于启动票据 |
| JS-08 | 参数改名：`authorize({scope})` 线上为 `scopes`；`request({header,timeout})` 线上为 `headers`、`timeout_ms` |
