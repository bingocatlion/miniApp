# dimina ext 桥协议（MP* 模块）

> 对应架构文档 T 节、U 节。前提：**不改 dimina 源码**（固定 v1.8.0 / JSSDK 1.0.72）。本文只使用 dimina 已有的 `wx.extBridge` / `wx.extOnBridge`（`wx.extOffBridge` 刻意不用，§5）与宿主侧 `registerExtModule` / `registerApi`。内核见 `mp-sdk-core.md`，JS 封装见 `miniapp-js-api.md`，原生注册代码见 `bindings.md`。

## 1. dimina 现状（协议设计的约束来源，2026-10-29 已在四端源码核实，见 01 §6 R26–R30）

| 事实 | 来源 | 对协议的影响 |
|---|---|---|
| `extBridge({module,event,data})` → `invokeAPI(event, {module, data, keep, success, fail, complete})`；消息 `{type:'invokeAPI', target:'container', body:{name, bridgeId, params}}` | [参: dimina/fe/packages/service/src/api/core/ext/index.js]、[参: …/api/common/index.js `invokeMessage`] | 线上事件名一律用**限定名** `<Module>.<event>`（如 `MPFile.upload`），不可能与 wx 标准 API 同名 |
| Android 路由顺序：标准 API → `params.module` 存在则 extBridge → `${module}_` 前缀则 extOn/Off | [参: dimina/android/…/api/ApiRegistry.kt `invoke`] | Android 可把限定事件名经 `MiniApp.getInstance().registerApi(BaseApiHandler)` 注册为“标准 API”，先于 ext 路由命中，`handleAction` 带 appId，用于交叉校验（§4） |
| 四端 ext handler 签名都是 `(event, data, callback)`，**拿不到调用方 appId**；Android ext handler 为全局单例，Harmony 按 `DMPApp` 实例注册 | [参: ExtModuleHandler.kt]、[参: DMPExtModuleHandler.swift]、[参: DMPContainerBridgesModule+Ext.ets]、[参: fe/packages/container/src/index.js] | appId 由启动票据 `mplt_` 决定（§4，R28） |
| 启动 query 在四端都到达 `wx.getLaunchOptionsSync().query`：Android 经 `MiniProgram.path = "pages/x?__mpt=T"`，iOS / Harmony 经 `DMPLaunchConfig.query`，Web 经 `openApp` 的 path | 同上 | 票据走启动 query `__mpt`（§4） |
| `extOnBridge` 不向原生传任何 data；订阅的 `onFail` 只写日志，**不回 JS**；`extOffBridge` 带回调会被当成新订阅 | ApiRegistry.kt `handleExtOnBridge`、DMPContainer.swift | 订阅两步走：`<Module>.watch` 一次性调用（带票据、能收错误）→ `extOnBridge` 只收事件；取消用 `<Module>.unwatch`，**不调用** `extOffBridge`（§5，R29） |
| 同 `${module}_${event}` 重复订阅先取消旧订阅 | 同上 | 每个 module 在 JS 侧只保留一条原生订阅，JS 多路分发 |
| 小程序销毁时取消全部订阅（`clearExtSubscriptions(appId)` / `cancelAllSubscriptions`） | 同上 | 原生 Runnable 必须幂等、可在任意线程调用 |
| 成功回调自动加 `errMsg: "${event}:ok"`；失败若无 `errMsg` 补 `"${event}:fail"` | ExtBridgeApi.kt、ExtBridgeCallback | 失败体自己填 `errMsg`，格式见 §3 |
| 清单 URL 由 dimina 原样 GET，无 header 钩子；iOS / Web 复用旧 URL；非 2xx 或缺 `packageUrl` 时继续运行本地包（无本地包则中止启动） | `RemoteUpdateManager.*` | 清单只带长期令牌 `mt=mpmt_…`（R26），不做逐次签名；下架 / 封禁靠启动前 `dist.launch.check`（R27，§4） |
| 注册：Android/iOS 全局（`Dimina.getInstance().registerExtModule`、`DMPAppManager.sharedInstance().registerExtModule`）；Harmony 按 `DMPApp` 实例（`DMPApp.registerExtModule`）；Web `container.registerExtModule` / `container.registerApi` | Dimina.kt:299、DMPApp.ets:694 | Harmony 闭包可取 `app.appConfig.appId` 交叉校验 |
| 虚拟路径前缀默认 `difile://`，可 `setVirtualFilePrefix` | [参: dimina/android/…/common/PathUtils.kt:17] | 文件参数传虚拟路径（§8） |

## 2. 模块与版本

| 模块 | 能力（`ext.mpCapabilities`） | 默认注册 | 依赖 feature |
|---|---|---|---|
| `MPAuth` | 无需声明（核心） | 是 | 核心 |
| `MPFile` | `file` | 是 | `file` |
| `MPMedia` | `media`（动画 / 贴纸另需 `animation`） | 是 | `media` / `animation` |
| `MPStore` | `store` | 是 | `store` |
| `MPRequest` | `request` | 是 | `request` |
| `MPUpdate` | 无需声明 | 是 | `updates` |
| `MPIM` | `im`（E2EE 另需 `e2ee`） | feature 开时 | `im` / `im-group` |
| `MPP2P` | `p2p` | feature 开时（Web 不注册） | `p2p` |

`bridge_version` 当前为 **1**。每个模块都响应 `<Module>.__hello`：

```json
// wx.extBridge({module:'MPAuth', event:'MPAuth.__hello', data:{__mp:{v:1, appId:'mp_app_…', ticket:'mplt_…'}}})
// success
{ "bridge_version": 1, "min_bridge_version": 1, "sdk_version": "0.3.2", "contract_release_id": "cr_2026_10_29_01",
  "modules": ["MPAuth","MPFile","MPMedia","MPStore","MPRequest","MPUpdate"],
  "capabilities": ["file","media","store","request"], "platform": "android", "errMsg": "MPAuth.__hello:ok" }
```

规则：JS 壳 `v` > 宿主 `bridge_version` → JS 壳降级到宿主版本已有事件，调用不存在的事件返回 `9013 BridgeEventUnknown`；`v` < `min_bridge_version` → 所有调用失败 `9014 BridgeTooOld`（提示升级 `@mp/miniapp-sdk`）。版本只增事件和字段，不改语义；破坏性变更升 `bridge_version` 并在宿主保留上一版本 12 个月（对齐 SDK 兼容窗口，api-conventions §8）。

握手报告编译进产物的模块和当前票据审核通过的能力。平台来自宿主注册的设备，`contract_release_id` 由 `mp-contract` 在构建时嵌入，SDK 握手和服务端版本接口使用同一来源。

## 3. 统一信封

**请求** `data`：

```json
{ "__mp": { "v": 1, "appId": "mp_app_01JB…", "ticket": "mplt_9f2c…", "rid": "0193f…uuidv7" },
  "...事件参数（snake_case）": "..." }
```

Rust 宿主入口 `MpSdk::authorize_bridge_call(data_json, platform_app_id)` 在解析前按 UTF-8 字节检查 512 KB 上限，再校验 UUIDv7、票据和可用的宿主 appId。成功时返回该票据的 `LaunchPolicy`、请求 ID、桥版本及去掉 `__mp` 的事件参数。事件参数名使用 snake_case，参数值内的对象键原样保留。

```rust,ignore
let call = sdk.authorize_bridge_call(data_json, container_app_id);
match call {
    Ok(call) => dispatch_authorized(call),
    Err(error) => fail(error.to_failure_body("MPUpdate.watch")),
}
```

`container_app_id` 由宿主容器提供，iOS 等无法取得时可传 `None`。错误体使用宿主事件表中的限定名，票据拒绝日志只记录固定事件文本。

**成功**：事件结果对象（snake_case），dimina 补 `errMsg`。

**失败**（`callback.onFail`）：

```json
{ "errCode": 3004, "errMsg": "MPFile.upload:fail capability not declared: file",
  "code": 3004, "error_key": "error.miniapp.capability", "request_id": "0193f…",
  "retryable": false, "details": { "capability": "file" } }
```

- `errCode` 与 `code` 同值（`errCode` 给 wx 风格代码，`code` 给平台风格），取 `error-codes.md` 的码；SDK 本地错误用保留段 9000–9099，完整表见 `mp-sdk-core.md` §9（本文出现的 9xxx 均在该表内）。
- `request_id`：服务端返回的优先；无服务端交互时为 `__mp.rid`。
- `errMsg` 格式 `"<Module>.<event>:fail <英文短语>"`，不含用户输入、token、路径。
- 用户取消（同意页拒绝、选择器取消）：`errCode=9003`，`errMsg="…:fail cancel"`，与 wx 的 `fail cancel` 习惯一致。

**订阅推送**（`extOnBridge` 的 `callBack` 参数；流内错误只能以 `type:'error'` 事件到达 JS，因为 dimina 不把订阅 `onFail` 回传）：

```json
{ "type": "event", "sub": "w_17", "seq": 42, "payload": { } }
{ "type": "error", "sub": "w_17", "code": 3801, "error_key": "error.im.session", "errMsg": "…" }
{ "type": "end",   "sub": "w_17" }
```

## 4. 启动、appId 与票据（R27、R28）

handler 无 appId，可信上下文由**启动票据** `mplt_`（`ids-time-config.md` §1）建立：

1. 宿主只经 `MpPlatform.startMiniProgram(appId, …)`（[新]，包装 dimina 启动）启动小程序。SDK 先确保设备已登记（`dist.device.register`，得 `device_key_ref` 与清单令牌 `mpmt_`），再调 `dist.launch.check{app_id, device_key_ref, installed_version_code?}`。
2. `allowed=false` → SDK 不启动，向宿主回调 `LaunchRefused{reason}`（`reason ∈ delisted/suspended/host_not_bound/dimina_too_old`，宿主自行提示）；`action='uninstall'` 时 SDK 调 dimina `uninstallMiniProgram(appId)`。网络不可用时用本地缓存的上次结果：`allowed=true` 缓存 24h；`reason=delisted` / `suspended` 的拒绝结果不过期，直到下一次在线检查改写。
3. `allowed=true` → 返回 `launch_ticket`（`mplt_…`，到期 `ticket_expires_at`）。SDK 本地登记 `ticket → {appId, device_key_ref, expires_at}`，并把票据放进启动 query `__mpt`：Android 拼进 `MiniProgram.path`（`"<entry>?__mpt=<T>"`，`<entry>` 为宿主指定页或 `launch.check` 返回的 `path`），iOS / Harmony 写 `DMPLaunchConfig.query["__mpt"]`，Web 拼进 `openApp` 的 path。清单 URL 为 `{base}/v1/dist/apps/{appId}/manifest?mt=<mpmt_>&lang=<locale>`，**不**附 `ts/sign`（R26，服务端不强制）。
4. 小程序 JS 壳在 `mp.ready()` 时读 `wx.getLaunchOptionsSync().query.__mpt` 与 `wx.getAccountInfoSync().miniProgram.appId`，放入每次桥调用 `data.__mp`。原生桥用 `ticket` 反查 appId：票据不存在、过期或绑定的 appId ≠ `__mp.appId` → `1302 TenantAccessDenied`（`details.reason=ticket_mismatch`），记安全日志。
5. 交叉校验（能拿到时必须做，不一致按第 4 步处理）：Harmony 注册在 `DMPApp` 实例上，闭包取 `app.appConfig.appId`；Android 经 `MiniApp.getInstance().registerApi(BaseApiHandler)` 注册一次性限定事件和 `<Module>_onEvent`，从 `handleAction` 取得 appId，订阅还要匹配宿主记录的实际 Activity；Web 用 `container.registerApi` 处理器的 `this.appId`；iOS 只用票据。
6. 票据随容器销毁回调作废；进程重启后本地登记丢失，小程序须经 `startMiniProgram` 重新启动（dimina 冷启动同样会经过宿主入口）。

同一宿主内两个小程序伪造对方 appId 也拿不到对方票据（票据只出现在各自的启动 query）。

Dimina Web 未提供同步账号 appId 时，Web 宿主通过 `openApp` 同时注入保留参数 `__mpa`，其值是 `dist.launch.check` 给出的规范 appId。JS 壳以它组成桥信封。Rust 桥仍用本次票据和 Web 宿主实际容器的 appId 校验归属。

SDK 按平台源、宿主凭据和设备公钥保存经认证加密的启动决策。在线授权继续使用平台票据。网络不可达时，允许结果在最近在线检查后的 24 小时内有效，并受原始授权截止时间约束。每次离线启动登记一张新的本地 `mplt_` 票据，旧容器票据仍随销毁作废。离线恢复使用已缓存的审核能力、scope 和域名白名单，`MPUpdate.getLaunchInfo.from_cache` 为 `true`。下架和封禁结果持续有效，直到同一个规范应用的在线检查改写。

Web 宿主保存已核对的 `webBaseUrl`。收到 `from_cache` 的允许计划时，从同一平台源和同一发布版本的记录取得地址，随后由 Dimina 加载现有资源。分发不可达且缺少可用决策或发布地址时返回 9001。

## 5. 订阅模型（R29）

```
JS 壳                                              原生桥
extBridge(MPIM, 'MPIM.watch', {session_id,__mp}) ─▶ 校验票据；创建 sub="w_17"；成功 {sub} / 失败走 onFail（能回 JS）
extOnBridge(MPIM, onEvent)  （每个 module 首次 watch 成功后注册一次）
                                                  ─▶ handler("onEvent", {}, cb) → Runnable；推送只含已 watch 的 sub
                                            ◀───── cb.onSuccess({type:'event', sub:'w_17', seq, payload})
extBridge(MPIM, 'MPIM.unwatch', {sub,__mp})       ─▶ 取消 sub；最后一个 sub 取消后原生停止该 module 推送
```

- 每个模块只有一个逻辑订阅事件 `onEvent`，载荷 `payload.kind` 区分，`seq` 按 sub 单调，JS 壳丢弃重复。Android、Harmony 和 Web 通过容器归属选择票据。DiminaKit v1.8.0 的 iOS 宿主在启动时签发私有 `__mpStream`，JS 注册 `onEvent_<标识>`，原生查找对应的 SDK 实例、票据和 appId。每条物理回调只推送相应启动票据的 sub。
- **JS 壳永不调用 `extOffBridge`**（带回调会被 dimina 当成新订阅）；`extOnBridge` 注册在小程序生命周期内常驻，由 dimina 在销毁时清理。
- 流内错误（`code` 为 3801 等）以 `{type:'error'}` 事件投递；`watch` 本身的错误（票据、能力、参数）走 `onFail`。
- 背压：原生每个 sub 队列上限 256 条，进度类事件合并（只留最新），关键事实（消息、任务完成、授权撤销）不合并；溢出发 `{type:'error', code:9015, error_key:'sdk.event_overflow'}`，JS 壳先 `unwatch` 再重新 `watch`（对齐 `P-EVT-BP`）。
- 共用回调已注册时，新 sub 的首批事件可能早于 `watch` 成功响应到达。JS 壳按 sub 暂存，每个 sub 最多 256 条。暂存溢出或收到 9015 时沿用同一恢复流程。收到 `end` 时丢弃该 sub 尚未派发的暂存事件，终止该订阅。
- Runnable 调用后 SDK 停止该 module 的所有推送并释放全部 sub；可重入、幂等。

`MPUpdate` 的 Rust 订阅从 `watch` 成功时开始收集账号转换，覆盖 `onEvent` 回调接入前的间隔。同一账号状态下，连接和同步进度只保留最新快照。每个逻辑订阅独立维护 256 条待送事件和自己的 `seq`。新增一条不可合并的转换导致超限时，该订阅丢弃积压，发送一次 `9015`，随后等待 JS 用 `unwatch` 和 `watch` 恢复。重建后的订阅在已有物理回调上从 `seq=1` 取得当前快照。票据关闭、过期或解绑时，已排队的快照作废，回调收到 `end`。

文件、媒体和原生 P2P 的 `watch` 在编译特性、票据能力和账号绑定通过后登记订阅。文件、媒体请求须提供非空 `task_id`。订阅按票据和模块隔离，取消时仅释放所属订阅，票据失效时发送 `end`。当前票据的原生视频任务从首个回调包开始提供最新状态，未绑定任务的订阅仍提供票据生命周期通知。文件传输与 P2P 业务消息按各业务变更交付。

## 6. 事件目录

参数与结果为 snake_case；JS 壳负责 camelCase 转换。`[C]` 表示需要能力声明。表中 `event` 列为短名，线上事件名为 `<Module>.<event>`（§1）；每个有 `onEvent` 的模块都有 `watch` / `unwatch`（§5）。

事件 → 服务端方法（SDK 内部调用，均为 `api/catalog.md` 方法 ID；用户 token 指 `oauth.token.device` 签发的 `<app_id>.sdk` token）：

| 事件 | 服务端方法 |
|---|---|
| 启动（宿主侧，非桥事件） | `dist.device.register`、`dist.manifest_token.rotate`、`dist.launch.check`（能力集、域名白名单、规范 app_id 的权威来源）；`dist.manifest.get` 只由 dimina 自行请求 |
| 设备会话（`bind_app` 内部） | `oauth.device.challenge`、`oauth.device.session`；原生账号 `oauth.native.otp`、`oauth.native.register`、`oauth.native.login`、`oauth.session.logout` |
| `MPAuth.authorize` / `login` | `oauth.authorize`（`client_id=<app_id>`），需同意时 `ConsentUi` → `oauth.authorize.consent` |
| SDK 自用 token | `oauth.authorize`（`client_id=<app_id>.sdk`，`prompt=none`）→ `oauth.token.device`；刷新 `oauth.token`（`grant_type=refresh_token`，`client_id=<app_id>.sdk`，`Authorization: Device`） |
| `MPAuth.getUserInfo` | `oauth.userinfo`（用户 token） |
| `MPAuth.getSession` | `oauth.session.me` |
| `MPAuth.getAuthorizations` / `revokeAuthorization` / `openAuthorizations` | `open.authorizations.list` / `open.authorizations.revoke`（用户 token） |
| `MPFile.upload` / `download` / `query` / `delete` | `open.files.presign` + `open.files.complete` / `open.files.get` + `open.files.download` / `open.files.list` / `open.files.delete` |
| `MPStore.sync` | `open.store.sync.push`、`open.store.sync.pull`（scope `store.sync`） |
| `MPMedia.stickerPacks` | `open.stickers.packs.list` |
| `MPUpdate.track` / `flush` | `dist.events.batch` |
| `MPIM.open` | `oauth.im.credentials` + IM 协议连接 |

不在桥上暴露（服务端到服务端或开发者服务器专用）：`dist.host_sessions.*`、`dist.auth.code2session`、`oauth.token`（机密客户端）、`oauth.introspect`、`oauth.revoke`、`open.users.*`、`open.im.messages.send`、`open.notify.send`。

### MPAuth

| event | 请求 | 成功 | 关键失败 |
|---|---|---|---|
| `authorize` | `{scopes:["openid","profile","file.write"], prompt?:"none"\|"consent"}` | `{code, code_verifier, granted_scopes[], expires_in:60}`（code 属 `client_id=<app_id>`，给开发者服务器兑换） | 3412、3413（`prompt=none` 且需同意）、1206 设备数超限、9003 用户拒绝、9011 未登录且用户关闭登录页 |
| `login` | `{}` | `{code, code_verifier, expires_in:60}`（scope=`openid`，静默） | 1206、9011 |
| `getUserInfo` | `{with_scopes?:["profile","phone"]}` | `{openid, unionid?, nickname?, avatar_url?, locale?, phone_number?, email?}` | 3413、3414 |
| `getSession` | `{}` | `{openid, scopes[], account_state:"authenticated"\|"reauth_required"\|"unbound", expires_at}` | — |
| `getAuthorizations` | `{}` | `{items:[{id, scopes[], granted_at, last_used_at}]}`（本小程序） | — |
| `revokeAuthorization` | `{id}` | `{}` | 1002 |
| `openAuthorizations` | `{}` | `{changed:boolean}`（UI Kit 页面关闭时返回） | — |
| `watch`/`unwatch` + `onEvent` | — | payload `{kind:"auth_changed", account_state, scopes[]}` / `{kind:"authorization_revoked"}` | — |

`MPAuth.watch` 使用本次启动票据，允许在绑定前注册。绑定前的 `auth_changed` 报告 `unbound`。绑定后，`scopes` 取当前应用账号中未过期的 SDK access receipt 与启动批准范围的交集。scope 到期会触发新的快照。OAuth 兑换收到授权撤销时，发起兑换的同一票据在回调中收到 `authorization_revoked`。切换账号时，回调清除旧绑定仍排队的授权数据。票据关闭或过期时交付 `end`。

设备会话签发返回 3414 后，`auth_changed` 报告 `reauth_required`，`scopes` 为空。完成启动票据和能力校验后，宿主桥只放行 `MPAuth` 调用和订阅。其他通过这些校验的模块返回 `9011 sdk.account_not_bound`。等待新的设备会话时沿用这一门控，绑定成功后仍有效的启动票据恢复调用。

### MPFile `[C:file]`

| event | 请求 | 成功 |
|---|---|---|
| `upload` | `{path:"difile://tmp/a.jpg", filename?, content_type?, sha256?, task_id?}` | `{file_id:"mp_file_…", size, sha256, url?, deduplicated:boolean}` |
| `download` | `{file_id \| url, task_id?, to?:"difile://usr/x.mp4"}` | `{path:"difile://…", size, from_cache:boolean}` |
| `getCached` | `{file_id}` | `{path?:string}` |
| `query` | `{cursor?, limit?:20}`（只列当前用户本小程序的文件） | `{items:[{file_id, filename, size, content_type, created_at}], next_cursor}` |
| `delete` | `{file_id}` | `{}`（同时清本地缓存） |
| `abort` | `{task_id}` | `{}` |
| `clearCache` | `{older_than_secs?}` | `{freed_bytes}` |
| `onEvent` | — | `{kind:"progress", task_id, transferred, total}`、`{kind:"state", task_id, state:"paused"\|"resumed"\|"failed"}` |

失败：1601、1602、3416（`allowed_domains.upload` / `download` 不含外部 `url`）、3700、3701、1304、9003（abort）。上传先 `MPFile.watch {task_id}`，再 `MPFile.upload`；进度只经订阅。

### MPMedia `[C:media]`

| event | 请求 | 成功 |
|---|---|---|
| `compressImage` | `{path, quality:0.0–1.0, max_width?, max_height?, format?:"jpeg"\|"png"\|"webp"}` | `{path, width, height, size}` |
| `compressVideo` | `{path, quality?:"low"\|"medium"\|"high", bitrate_kbps?, max_resolution?}` | `{task_id}`（异步） |
| `transcode` | `{path, container:"mp4", video_codec?:"h264"\|"hevc", audio_codec?:"aac"}` | `{task_id}` |
| `compose` `[C:file]` | `{timeline:{duration_ms, canvas:{width,height}, tracks:[{id, kind, source:{file_id}, time:{start_ms?,duration_ms?,source_start_ms?}, mix?:{volume?,fade_in_ms?,fade_out_ms?}}]}, output:{container:"mp4",resolution?:{width,height},fps?:1–240,audio_codec?:"aac"\|"none",audio_mix_policy?:"none"\|"replace"\|"mix"\|"keep_original"}}` | `{task_id}` |
| `getTask` / `cancelTask` | `{task_id}` | `{task_id, status:"queued"\|"running"\|"completed"\|"failed"\|"cancelled", progress, output_path?, error_code?, error?}` |
| `probe` | `{}` | `{video_encode:["h264",…], max_resolution, ffmpeg:boolean}` |
| `animationLoad` `[C:animation]` | `{path \| sticker_id, format?:"lottie"\|"apng"}` | `{asset_id, width, height, frame_rate, duration_ms}` |
| `animationCreatePlayer` / `play` / `pause` / `seek` / `release` | `{asset_id}` / `{player_id, …}` | `{player_id, state, frame}` |
| `stickerPacks` `[C:animation]` | `{cursor?}` | `{items:[{pack_id, title, items:[{id, thumb_url, format}]}], next_cursor}` |
| `onEvent` | — | `{kind:"task", task_id, status, progress, output_path?, error_code?, error?}`、`{kind:"frame", player_id, frame, width, height, frame_b64}`（`[C:animation]`，≤ 256×256） |

配置沙箱解析器的 Swift 和 Kotlin 宿主可通过小程序的 `sdk.media.compressImage` 调用原生图片编码。入口检查当前票据的 `media` 能力、应用绑定和文件归属，回执只包含输出虚拟路径及图片元数据。输入缺失返回 1600，格式不支持返回 9016，超限返回 1304。Web 的画布处理接入前，WASM 对此原生入口返回 9012 和 `details.reason=not_compiled`。 [宿主配置与示例](bindings.md#swift-和-kotlin-的应用图片压缩)

原生视频压缩和转码复用 `PlatformMediaProcessor`。提交返回 `task_id`，应用随后用同一票据调用 `watch`。任务完成在订阅建立前也能通过首包和 `getTask` 取得。排队和运行进度为 0，终态为 100。失败快照嵌入脱敏的 `error`；取消或失败时 `error_code` 保留稳定代码。其他票据和不存在的任务查询或取消统一返回 1002。WASM 上这四个视频入口返回 9012 和 `details.reason=not_compiled`。 [宿主配置与示例](bindings.md#swift-和-kotlin-的应用视频任务)

`transcode` 默认输出 H.264 和 AAC，输入没有音轨时输出无音轨。Apple 和 Android 可按设备能力输出 H.264／HEVC，将非 AAC 音轨转换为 AAC。Android 当前接受单条视频轨及最多一条音轨。SDK 校验编码器回读的轨道类型，收到不匹配或缺失的轨道信息时，任务以 9016 结束且不发布文件。终态回执仍使用原票据。 [转码回归合同](../../../crates/mp-server/tests/support/native_account_video.rs)

在 iOS 和 Android 的默认合成器中，`kind: "image"` 的轨道通过 `source.file_id` 引用单帧图片。`time.start_ms` 是输出时间线上的起点。`keyframes[].at_ms`（也可写作 `time_ms`）从图层起点开始计算，须按时间严格递增。关键帧可设置 `center`、`scale`、`rotation_deg` 或 `opacity`，省略字段时使用 `transform` 的对应值。`interpolation` 控制此帧到下一帧的变化，默认 `linear`，设为 `hold` 则保持当前值。 [小程序调用示例](miniapp-js-api.md#图片图层)

iOS 和 Android 的 `kind: "tgs"` 轨通过 `source.file_id` 引用 TGS 素材。动画时钟从 `time.source_start_ms` 加上轨道内经过的时间计算，变换关键帧仍使用轨道相对时间。`render.background` 采用 `transparent`。`render.loop` 默认开启，关闭时在素材结束后透明。 [调用示例](miniapp-js-api.md#tgs-动态素材)

iOS 和 Android 支持以 `kind: "webm"` 引用已发布的 VP8 或 VP9 WebM 文件，沿用相同的素材偏移、循环和关键帧设置。渲染器按素材自身的帧时间戳选择绘制内容。 [调用示例](miniapp-js-api.md#webm-动态素材)

`compose` 的 `output.fps` 为可选整数，iOS 与 Android 均按设备能力支持。Android 在输出时间线上取样并核对封装后的实际帧时间。无法达到指定帧率时，任务以 9016 结束。 [宿主配置](bindings.md#swift-和-kotlin-的应用视频合成)

### MPStore `[C:store]`

| event | 请求 | 成功 |
|---|---|---|
| `get` | `{key}` | `{value?:any, updated_at?}` |
| `set` | `{key, value:any(JSON), ttl_secs?}` | `{}` |
| `remove` | `{key}` | `{}` |
| `query` | `{prefix, limit?:50, cursor?}` | `{items:[{key, value, updated_at}], next_cursor}` |
| `clear` | `{}` | `{removed}` |
| `info` | `{}` | `{keys, bytes, limit_bytes}` |
| `sync` | `{}` | `{pushed, pulled, conflicts}`（需 scope `store.sync`；冲突以服务端接收时间后写者胜，败方值存 `__conflict::{key}` 7 天） |

限制：key ≤ 256 字节 UTF-8、无 NUL；value 序列化后 ≤ 256 KB；超限 1001。配额超 → 1304。

### MPRequest `[C:request]`

| event | 请求 | 成功 |
|---|---|---|
| `request` | `{url, method, headers?, data?, data_type?:"json"\|"text", timeout_ms?, with_token?:true, task_id?}` | `{status_code, headers, data}` |
| `abort` | `{task_id}` | `{}` |

请求沿用当前容器票据的 `allowed_domains.request`。每次启动从 `dist.launch.check` 刷新白名单，仅允许匹配主机和端口的 HTTPS URL。名单缺失或目标未获授权时返回 3416。SDK 管理 `Authorization`、`Cookie`、`Host` 和 `Proxy-Authorization`，调用方传入这些头时返回 1001。`with_token=true` 使用当前账号和应用的最小 `openid` scope，附带 `Authorization: Bearer mpat_…`。开发者服务器返回 401 且 `WWW-Authenticate` 指明 `invalid_token` 时，SDK 刷新凭据后重放一次。

原生和 Web 宿主在异步桥执行请求。网络不可达直接返回 9001，调用结束后没有待发送记录。默认超时为 60 秒，超时返回 9002。应用可以提供 UUID `task_id`，用同一容器票据调用 `abort` 中止执行中的任务，被中止的调用返回 9003。响应体上限为 10 MiB，HTTP 状态和正文通过成功回执返回，包括非 2xx 状态。GET 的 `data` 作为查询参数，其他方法以 UTF-8 文本或 JSON 发送。响应默认尝试解析 JSON，解析失败时保留文本。`data_type=text` 始终返回文本。

```js
const response = await mp.request({
  url: 'https://api.example/status',
  method: 'GET',
  data: { page: 1 },
  timeout: 3000,
})
console.log(response.statusCode, response.data)
```

### MPUpdate

| event | 请求 | 成功 |
|---|---|---|
| `track` | `{events:[{type, scene?, ts, props?}]}`（≤ 50 条 / 次） | `{queued}` |
| `flush` | `{}` | `{sent}` |
| `getLaunchInfo` | `{}` | `{version_code, version_name, scene, from_cache:boolean}` |
| `onEvent` | — | `{kind:"readiness", vector:{…}}` |

`track` 将整批事件写入当前票据对应应用的持久队列。应用 ID 和版本取自票据，默认场景取自启动回执。仅接收分发服务支持的五种事件，时间戳为毫秒。任一条无效时拒绝整批。`queued` 是入队后待发条数。更新失败仅传送约定原因，其余属性不进入分发收件箱。

`flush` 向 `dist.events.batch` 发出一批签名事件，`sent` 是服务接受的条数。队列为空或仍在退避时返回 0，未确认的事件继续保留。没有宿主版本与语言元数据的桥调用使用 `unknown` 和 `und`。

```js
mp.track('launch', undefined, { scene: 1001 })
const { sent } = await mp.track.flush()
```

`getLaunchInfo` 读取当前票据记录的启动版本。新版 `dist.launch.check` 返回已选中的 `version_code` 和 `version_name`，在线启动的 `from_cache` 为 `false`。宿主默认场景为 1001，Rust 宿主可在 `prepare_launch_in_scene` 时传入场景。旧回执没有版本字段时，此查询返回 9012 和 `details.reason=launch_info_unavailable`。

Rust 宿主通过 `bridge_invoke("MPUpdate", "MPUpdate.watch", data_json, container_app_id)` 注册逻辑订阅，再用同一启动票据调用 `bridge_subscribe("MPUpdate", ticket, container_app_id)` 取得事件流。`next().await` 返回可序列化为 §3 格式的 `BridgeEvent`。每个 `sub` 从 `seq=1` 发初始就绪快照，后续编号连续递增。读取较慢时就绪快照合并到最新状态。容器票据关闭、到期或解绑时，仍有效的 `sub` 收到 `end`。

```rust,ignore
let watch = sdk.bridge_invoke("MPUpdate", "MPUpdate.watch", data_json, container_app_id)?;
let mut events = sdk.bridge_subscribe("MPUpdate", ticket, container_app_id)?;
let cancel_on_destroy = events.cancellation();
while let Some(event) = events.next().await {
    host_on_event(serde_json::to_string(&event)?);
}
```

`MPUpdate.unwatch` 只取消当前票据名下的 `sub`，重复取消返回成功。`cancellation()` 返回可从宿主其他线程调用的幂等闭包，用于容器销毁时解除整条 `MPUpdate` 流。宿主在完成 `bind_app` 后注册就绪订阅。

### MPIM `[C:im]`

| event | 请求 | 成功 |
|---|---|---|
| `open` | `{type:"support"\|"notify", encryption?:"none"\|"e2ee"}` | `{session_id, peer:{kind, name, avatar_url}}` |
| `send` | `{session_id, client_message_id, content:{text?, file_id?, sticker_id?}}` | `{message_id, sent_at}` |
| `history` | `{session_id, before?, limit?:30}` | `{items:[…], has_more}` |
| `dialogs` | `{cursor?, limit?}` | `{items:[{session_id, unread, last_message}], next_cursor}` |
| `markRead` / `close` | `{session_id, up_to?}` | `{}` |
| `groupCreate` / `groupInvite` / `groupLeave` `[im-group]` | `{…}` | `{group_id}` |
| `groupOpen` `[im-group]` | `{group_id}` | `{session_id}`（宿主确认成员资格后发行会话） |
| `onEvent` | — | `{kind:"message", session_id, message}`、`{kind:"connection", state}`、`{kind:"read", …}` |

失败：3800、3801、3802；E2EE 会话被租户禁用 → 1103。

连接监听使用 `MPIM.watch {}`，对应 JS 的 `mp.im.onConnection`。宿主完成 `bind_app` 后，监听以 `{kind:"connection", state:"offline"}` 或当前的真实连接状态开始。Rust 宿主通过 `AppSession::im()` 开启连接，Web 宿主调用已绑定会话的 `connectIm()`。监听本身只观察该票据的连接。连接凭据兑换收到 3801 时，已建立的监听从 `MPIM.onEvent` 收到 `type:"error"` 和 `error_key:"error.im.session"`，`errMsg` 使用固定文案。含 `session_id` 的消息监听随会话授权接入。

### MPP2P `[C:p2p]`（仅 Native）

| event | 请求 | 成功 |
|---|---|---|
| `discover` | `{timeout_ms?:3000}` | `{peers:[{peer_id, display_name, same_user:boolean}]}` |
| `connect` / `disconnect` | `{peer_id}` | `{conn_id, encryption:"e2ee"}` |
| `send` | `{conn_id, payload:any(≤64KB) \| file_path}` | `{delivery:"sent"\|"queued"}` |
| `mailboxSync` | `{limit?}` | `{received, pending}` |
| `onEvent` | — | `{kind:"peer", state:"found"\|"lost", peer_id}`、`{kind:"message", conn_id, payload}` |

## 7. 能力门控

1. 小程序在 `app.json` 声明：`{"ext": {"mpCapabilities": ["file","media","store","request"], "mpScopes": ["openid","profile","file.write"]}}`。
2. 上传时 `dev.versions.upload` 的 `declared_capabilities[]` / `declared_scopes[]` 与 app.json 一致，审核确认。
3. 运行期权威来源：`dist.launch.check` 响应里的 `capabilities[]` / `scopes[]` / `allowed_domains`，按启动票据缓存到 `ReadinessVector.capabilities`，本次启动内有效，每次启动刷新。SDK 不再自取清单。
4. 门控顺序：JS 壳本地预检 app.json（快速失败）→ 原生桥按审核集校验 → 服务端再校验。任何一层拒绝都返回 `3004`，`details.capability`。
5. 宿主未编译该 feature：返回 `9012 SurfaceDisabled`（不是 3004），JS 壳可用 `mp.canIUse('file.upload')` 预判。

一次性调用和订阅共享 Rust 事件目录。通过票据校验后，未编译的模块或事件返回 `9012` 并附 `details.reason=not_compiled`。由宿主禁用的模块返回 `9012` 并附 `details.reason=disabled_by_host`。模块已启用且当前票据具备所需能力时，一次性调用先校验本地文件参数，再派发到处理器。暂无处理器的事件返回 `9012` 并附 `details.reason=not_implemented`。握手返回本实例启用的模块与票据授予的能力，供小程序继续判断。

## 8. 大载荷与路径

- **只传路径，不传字节**：文件、图片、视频一律 `difile://…` 虚拟路径（前缀以宿主 `DiminaConfig.virtualFilePrefix` 为准，JS 壳从 `wx.env.USER_DATA_PATH` 推断）。原生用 `VirtualPathResolver` 解析到 `{dimina 沙箱}/{appId}/…`，拒绝 `..`、绝对路径、他人 appId 目录（1103）。
- Rust 桥检查 `MPFile.upload.path`、`MPFile.download.to`、`MPMedia.compressImage` / `compressVideo` / `transcode` / `animationLoad` 的 `path`，以及 `MPP2P.send.file_path`。路径非法时返回 `1103 error.permission.denied` 和 `details.reason=invalid_virtual_path`，失败体省略原始路径。校验查看原始及 URL 解码后的路径段，拒绝空段、控制字符、跨应用目录和有歧义的分隔符。宿主解析器以票据确定的 appId 解析文件并检查实际文件的沙箱归属。
- 原生 `MPMedia.compose` 需要 `media`、`file` 能力及应用的 `file.read` 授权。轨道的 `source.file_id` 使用 Open API 已发布文件的引用。SDK 通过签名下载将素材放入当前票据的任务目录。调用方传入路径或 URL 时返回 1103。配置 `PlatformMediaCompositionProcessor` 后，可用视频任务的查询、订阅和取消接口取得结果。iOS 和 Android 的 Dimina 宿主会在初始化沙箱解析器时安装默认处理器。宿主缺少处理器或当前时间线超出处理器能力时返回 9016。 [宿主配置与支持范围](bindings.md#swift-和-kotlin-的应用视频合成)
- Swift 和 Kotlin 宿主的 `VirtualPathResolver` 可注入 Dimina 的沙箱映射。`AppSession` 共享 Rust 桥的虚拟路径校验，并检查回调返回文件的真实目录归属。 [宿主绑定示例](bindings.md#swift-和-kotlin-的应用沙箱路径)
- SDK 输出文件写到本 appId 的 dimina 临时目录并返回虚拟路径，小程序可直接 `<image src>`。
- 单次 `data` 序列化 ≤ 512 KB（JSON 字符串过桥要拷贝两次）；超限 1001 `details.reason=payload_too_large`。
- 二进制小块（P2P、Store）用 base64 字段 `*_b64`，计入上限。

## 9. 线程规则

| 端 | handler 被调线程 | 规则 |
|---|---|---|
| Android | dimina 桥线程 | handler ≤ 1 ms 返回：解析 JSON、校验 ticket 后 `sdk.scope.launch { … }`；回调通过 `Handler(Looper.getMainLooper()).post` 回到主线程再调 `callback.onSuccess`（dimina 的 `responseCallback` 线程安全性未承诺） |
| iOS | 容器调用线程 | `Task { … }` 进入 SDK；`await MainActor.run { callback.onSuccess(…) }` |
| Harmony | ArkTS 主线程 | NAPI 调用立即返回 Promise；结果经 `napi_threadsafe_function` 回 ArkTS 线程 |
| Web | 页面主线程 | wasm Promise；Worker 中运行 service 层时经 postMessage |

任何端禁止在 handler 内同步等待网络或 `block_on`。返回的 Runnable / 闭包可在任意线程调用，内部只置取消标志并 `abort` 任务。

## 10. wx 开放接口映射

dimina 声明了 `wx.login` / `wx.getUserInfo` / `wx.authorize` 的 JS 入口（[参: fe/packages/service/src/api/core/open-api/{login,user-info}/index.js]，均为 `invokeAPI('login'|…)`），但三端无原生处理器，调用不会回调。不改 dimina 的做法：`@mp/miniapp-sdk/wx-compat` 在小程序 `app.js` 首行引入，**在 JS 层替换 `wx` 对象上的方法**：

| wx API | 映射 | 返回形状（wx 兼容） |
|---|---|---|
| `wx.login(opts)` | `MPAuth.login` | `{code, errMsg:"login:ok"}`；`codeVerifier` 额外附在 `res.codeVerifier` |
| `wx.checkSession` | `MPAuth.getSession` | `account_state==authenticated` → success |
| `wx.getUserInfo` / `wx.getUserProfile` | `MPAuth.authorize(['profile'])` → `getUserInfo` | `{userInfo:{nickName, avatarUrl, language}, rawData, signature:"", errMsg}`（`signature` 恒空，开发者服务器应用 token 校验） |
| `wx.authorize({scope})` | `scope` 以 `scope.mp.` 开头或在平台 scope 目录内 → `MPAuth.authorize`；其他（`scope.camera` 等）→ 调原 `wx.authorize` | `{errMsg:"authorize:ok"}` |
| `wx.getSetting` | 原结果 ∪ `MPAuth.getSession.scopes`（映射为 `authSetting['scope.mp.<scope>']`） | 原形状 |
| `wx.openSetting` | `MPAuth.openAuthorizations` | `{authSetting}` |
| `wx.request` | 不替换（dimina 由宿主实现）；需要 token 时显式用 `mp.request` | — |

服务端兼容：`code` 可走 `dist.auth.code2session`（AppSecret）或标准 `oauth.token`（code + verifier）。

## 11. Web 容器变体

- 宿主是 dimina Web 容器：`container.registerExtModule('MPFile', ({event, data, success, fail}) => unsubscribe?)`。实现为 `@mp/host-web`（`bindings.md` §5）调用 wasm `MpSdk`。
- 差异：`MPP2P` 不注册；`MPMedia.compressVideo/transcode/compose` 返回 9016（与 dimina Web 不支持 `compressVideo` 一致）；`compressImage` 用 OffscreenCanvas；文件路径为 OPFS / `blob:`，`VirtualPathResolver` 映射到 OPFS 句柄；Store 用 IndexedDB `{database_name}_store_{appId}`（`database_name` 每个 `MpSdk` 实例一份）；清单附带的 `webBaseUrl`（R30）由 dimina Web 自己使用，SDK 不改写；SecureStorage 用 IndexedDB + WebCrypto 不可导出 AES-GCM 密钥。
- 授权 UI：wasm 不渲染原生页，`ConsentUi` 由 `@mp/host-web` 用 DOM 弹层实现（同源宿主页面，不在小程序 iframe 内）。

`MPAuth.authorize` 从经过三方校验的启动票据取已绑定会话和小程序 ID，并为每次调用独立生成 S256 verifier。浏览器宿主将同意页渲染在宿主文档，默认允许用户逐项选择。宿主也可注入 `showConsent(prompt, signal)`。提示只包含应用名称和 scope 文案，票据或绑定失效时信号关闭提示。SDK 将决定提交到 Auth。拒绝返回 9003，Auth 的无效 scope 返回 3412，批准回传授权码、verifier 和实际授权范围。

## 12. 测试点

| 编号 | 用例 |
|---|---|
| BR-01 | 四端同一 fixture：每个事件的请求 / 成功 / 失败 JSON 字段集一致（`E-FX`） |
| BR-02 | 伪造他人 appId + 自己票据 → 1302；无票据 / 过期票据 → 1302；Android / Harmony / Web 交叉校验 appId 不一致 → 1302 |
| BR-03 | 订阅：小程序销毁后 Runnable 被调用，SDK 侧 sub 数归零；JS 壳全程未调用 `extOffBridge` |
| BR-04 | 未声明 `file` 调 `MPFile.upload` → 3004；宿主未编 `im` 调 `MPIM.open` → 9012 |
| BR-05 | `wx.login` 在不改 dimina 的情况下返回 code，服务端 `code2session` 成功 |
| BR-06 | handler 主线程耗时 < 1 ms（`E-PERF`） |
| BR-07 | 512 KB 上限、`..` 路径、跨 appId 路径全部拒绝 |
| BR-08 | 四端启动：`__mpt` 经 Android `MiniProgram.path`、iOS / Harmony `DMPLaunchConfig.query`、Web `openApp` path 到达 `getLaunchOptionsSync().query` |
| BR-09 | `launch.check` 返回 `allowed=false, action=uninstall` → 不启动且本地包被卸载；离线时 24h 内用缓存放行，`delisted` 缓存不过期 |
| BR-10 | `<Module>.watch` 失败（票据错 / 3801）经 `onFail` 回 JS；流内错误以 `type:'error'` 事件到达 |
| BR-11 | 清单 URL 只含 `mt` 与 `lang`；iOS / Web 复用旧 URL 期间令牌轮换（新旧并存 7 天）不导致清单失败 |

`MPUser`：架构 T 节的 `MPUser` 模块不单独存在，并入 `MPAuth.getUserInfo`；`mp.user` 在 JS 壳中实现。
