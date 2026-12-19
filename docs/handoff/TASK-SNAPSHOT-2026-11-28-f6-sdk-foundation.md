# F6 平台 SDK Foundation 研发快照

## 2026-11-28 · 初始化与宿主签名密钥

- Rust `MpSdkBuilder::build` 以解析后的存储根预留实例。同一 Host Key、平台 origin、签名密钥及执行器配置复用同一 `Arc`。不同配置占用同一根返回 `AlreadyInitialized`（9021）。已释放实例的根可重新取得。
- 原生使用每实例 Tokio runtime，最多四线程，或者注入宿主的 `Handle`。浏览器以独立数据库名为实例存储标识。平台 IM 换凭据和 Foundation 共享 HTTPS origin 与本地回环例外的校验规则。
- RED 分别观察到尚未实现的构建与执行器桩、存储根别名导致实例不一致、口令原始缓冲区仍有字节。GREEN 验证五路并发、零 HTTP 请求、零存储写入、跨环境独立实例、宿主运行时继续可用及 43 字节原始口令全部清零。
- 最小原生 SDK 库及集成测试通过 264 项，带 IM 的 SDK 库及目标合同通过 1062 项，UniFFI 库通过 145 项。WASM `im,management-dev` 编译、OpenSpec 严格验证、详细设计引用、生成物和迁移锁检查通过。
- F6 4.2 已完成。4.1 的平台 HTTP 客户端、存储工厂、模块配置和宿主端口待接入。4.3 就绪事件和 4.4 应用会话仍是平台 `AppSession.im()` 的前置任务。
- Rust 调用见 [Foundation 接入示例](../detailed-design/sdk/mp-sdk-core.md#rust-foundation-接入示例)。

## 2026-11-28 · 小程序命名空间与 KV

- 应用 ID 统一使用 `mp_app_` 加规范 Crockford UUID。构造命名空间时拒绝别名、路径穿越、跨实体前缀和非法数字编码。应用 ID 可安全用于 KV 前缀、文件目录、IM 域和凭据键。
- `AppKv` 复用既有 KV envelope、TTL 和删除逻辑。内存存储合同对同实例两 app、两个隔离实例的同 app 及旧数值 app 使用同一个业务键，检查各自写入、读取、删除与过期结果。
- RED 分别触发命名空间构造和 KV view 的未实现桩。应用会话、凭据与 IM 持久化仍需接入，4.5 保持进行中。
- 最小 SDK 库与集成测试通过 266 项，带 IM 的 SDK 库及目标合同通过 1066 项，内核测试与文档示例通过 14 项。WASM 核心、OpenSpec 及详细设计引用检查通过。

## 2026-11-28 · 设备登记与会话

- SDK 与服务端共用 Host Key 请求签名实现。请求正文和头携带同一 UUIDv7，区分同秒独立的已签名调用。SDK 按路由段使用宿主配置的 Dist 或 Auth origin。
- `DeviceSessionProvider` 通过真实 HTTP 完成设备注册、60 秒挑战及 Ed25519 签名会话交换。返回的设备凭据与注册清单令牌经格式及有效期校验并置于清零缓冲区。五路并发只登记和签发一次，时钟推进至第 23 小时后，以及针对同一回执并发发出 3414 重试时，各签发一次且复用设备登记。
- RED 分别在并发登记用例及 3414 恢复用例触发未实现桩。SDK 用例已通过。4.6 的清单续期仍需 F3 轮换路由，4.4 的应用绑定与就绪状态仍待接入。
- 最小 SDK 共通过 268 项，含 IM 回归通过 1066 项，共享内核测试与文档示例通过 21 项。PostgreSQL 17、Redis 下的三项生产进程路由与设备会话仓储合同通过。WASM 核心编译通过。
- 设备签名端口与调用示例见 [SDK 详细设计](../detailed-design/sdk/mp-sdk-core.md#rust-设备会话)。

## 2026-11-28 · 清单令牌轮换

- F3 11.7 的正式 API 以 Host HMAC、设备 Ed25519 和 300 秒窗口授权轮换。0054 迁移只为分发域提供受租户与宿主约束的公钥锁。验签和轮换同事务持有该锁。
- 真 API RED 是 HTTP 404。GREEN 通过受限分发角色的 MF-16，以及过期签名、错误密钥、设备换钥后旧签名拒绝。新旧令牌保留策略和秒级过期由 PostgreSQL 仓储验证，迁移正向、回滚及重应用合同通过。
- SDK 的清单读取入口在到期前七天轮换。RED 触发未实现桩，GREEN 通过并发单次轮换、Host 签名、设备证明及回执复用。F6 4.6 完成，应用绑定、就绪事件及持久化宿主端口继续按原任务跟踪。
- 最小 SDK 共通过 269 项，含 IM 的 SDK 库与重点合同通过 1064 项，WASM 编译通过。PG17 服务端清单及设备路由通过 16 项，0054 正反向迁移通过。

## 2026-11-28 · Rust 在线启动与票据绑定

- MpSdkBuilder 注入设备签名端口，Foundation 保持延迟登记。prepare_launch 与 prepare_launch_with 完成设备登记、签名启动检查、别名归一、票据登记和仅有 mt/lang 的清单 URL。
- TicketBook 在 SDK 实例内按摘要保存已批准能力、scope 和域名。错应用、错实例、到期及已关闭的票据返回 1302。在线拒绝透传卸载操作，取消已知应用的票据。关闭单个容器保留其他有效容器。
- 两次 RED 分别在启动接入和容器作废触发未实现桩。GREEN 通过使用发布契约样本的真实签名 HTTP 测试，覆盖成功、拒绝、票据作废和 Debug 脱敏。F3 12.5、F7 6.2 完成，桥和离线持久化继续跟踪。
- 轻量原生 SDK 含更新模块的测试通过 281 项，含 IM 的 SDK 库与重点合同通过 1069 项。最小构建、WASM 编译及 OpenSpec 严格验证通过。

## 2026-11-28 · 清单轮换故障回退

- 轮换临时失败时读取未过期的现有清单令牌，保留原到期时间。设备拒绝与无有效回执的情况返回错误。
- RED 是实际签名 HTTP 的 1003。GREEN 通过 1003 复用、3400 拒绝、七天轮换和仅含 mt/lang 的 BR-11 合同。F7 6.1 完成。
- 轻量原生 SDK 含更新模块通过 282 项，带 IM 和更新模块的 WASM 核心编译通过。

## 2026-11-28 · Rust 应用会话绑定

- `bind_app` 使用当前容器的启动票据和设备会话建立应用句柄。五路相同调用只发出一次设备会话请求，共享相同绑定代数和账户引用。绑定期间发布账户状态。
- RED 触发绑定桩。GREEN 通过签名 HTTP 的共享成功与 1206 拒绝，覆盖失败回到 Unbound、合法重试、解绑后旧句柄失效及新代数。原生文件清理验证保留选项和相邻应用隔离。
- 原生轻量 SDK 回归 284 项通过，带 IM 的 SDK 与重点合同 1072 项通过，最小 feature 和 WASM `im,management-dev,updates` 编译通过。
- F6 4.4 完成。应用级持久化、交互式账户流程、就绪事件桥和 `AppSession.im()` 继续跟踪。Rust 示例见 [应用会话](../detailed-design/sdk/mp-sdk-core.md#rust-应用会话)。

## 2026-11-28 · SDK 静默授权

- `POST /oauth2/authorize` 为 `<app_id>.sdk` 签发 60 秒有效的独立授权码并只保存摘要。服务端核对 S256、公用子客户端的规范 app ID、设备身份、宿主绑定及可用 scope，通过同一 SQL 语句核对资格并写入。
- 受限 PG17 的真实 HTTP RED 是 404。GREEN 查验授权码摘要、设备、用户、客户端、scope 去重和期限。OAuth 契约与生成物同步扩充。
- 服务端库与 HTTP、PostgreSQL 契约共通过 436 项。回归验证 PKCE 降级、未知 scope、撤销同意、租户禁用 scope、撤销宿主绑定、未登录提示及撤销设备。内核与契约 25 项、生成器 45 项通过。
- F6 4.7 继续跟踪设备端兑换和刷新、宿主账户端口。Auth 请求见 [SDK 静默授权](../detailed-design/services/mp-auth.md#sdk-公共子客户端的静默授权)。

## 2026-11-28 · SDK 授权码兑换

- 真实 HTTP RED 是兑换返回 404。GREEN 经认证面 URL-encoded 表单签发 15 分钟 `mpat_`。含 `offline_access` 时创建绑定设备的 90 天刷新族及 30 天初始 `mprt_`。
- 兑换核对授权码、客户端、用户、设备、PKCE 和实时续用权限。受限 PG17 验证错设备和错客户端不会消费授权码，错误 verifier 作废本次授权，并发两次兑换只签发一次。0055 增加访问令牌的授权码来源，已验证重放时吊销单独访问令牌和整族。
- 静默授权和兑换分别按 JSON 和 URL-encoded 契约生成文档。服务端库及相关合同通过 437 项，0055 正向、回滚及重应用通过。设备刷新处理、客户端配额与 SDK 单飞仍由 F6 4.7 跟踪。

## 2026-11-28 · SDK 设备刷新与客户端额度

- `oauth.token.device` 轮换绑定同一设备和用户的 `mprt_`，更新刷新族代数、持久化缩小后的 scope，签发截止于刷新族期限的新凭据。
- HTTP 刷新 RED 是 400。客户端额度 RED 是第 301 次仍返回 grant 错误。受限 PG17 契约覆盖同意撤销、scope 扩大拒绝、期限裁剪和并发轮换。一方轮换成功，一方返回 3415，家族和访问令牌均被吊销，同事务写入一条订阅 webhook。
- 0056 恢复首代刷新族的 scope，回滚时吊销已轮换的 SDK 刷新族及关联访问令牌。SDK 刷新单飞与应用 IM 运行态由 F6 后续任务跟踪。
- 服务端库与相关合同共通过 439 项。0056 的回填、回滚及重应用通过。真实 Redis 验证同一客户端 300 次入窗，第 301 次返回 429、OAuth `slow_down` 和 `Retry-After`。

## 2026-11-28 · Rust SDK 应用令牌刷新单飞

- `AppTokenProvider` 通过签名装配后的应用会话使用当前 `mpdv_`，对指定的已批准 scope 执行 PKCE、子客户端兑换和刷新。共享状态随应用绑定释放，调用方只能使用这一应用代数及 scope 集合的凭据。
- RED 先后触发空白令牌入口和空白 1101 重试入口。GREEN 的真实 HTTP 合同核对设备头、PKCE verifier、表单字段和十路请求共享一次刷新，以及结果不确定时退役旧凭据。
- 轻量原生 SDK 回归通过 285 项，带 IM 的 SDK 库与重点合同通过 1073 项。最小 feature 及带 IM、管理端和更新模块的 WASM 编译通过。
- F6 4.7 的 SDK 刷新单飞已验证。宿主安全存储、交互式账户流程和 `AppSession.im()` 继续跟踪。 [Rust OAuth 示例](../detailed-design/sdk/mp-sdk-core.md#rust-应用-oauth-令牌)

## 2026-11-28 · AppSession IM 连接与授权续期

- Rust 应用会话通过当前设备、应用 OAuth 访问令牌和已登记设备证明建立 Wire2 v2 连接。票据使连接分属各自容器。SDK 核心读取与续期任务在票据关闭、到期或应用解绑时关闭传输。
- RED 先后为应用 IM 入口未实现，以及换 `mpat_` 后重认证被拒。0132 通过现有双凭据授权查验限制同通道轮换，授权必须属于同一客户端和设备。
- 实际 OAuth、受限 PG17 与本地 WSS 已连接，验证应用就绪为 Online。启动和设备证明使用本地夹具。消息互发、断线补齐及各宿主入口仍由 F5 与 F6 后续任务跟踪。
- 带 IM 的 SDK 回归 1073 项、轻量设备会话 8 项、Wire2 授权 9 项、本地 WSS 2 项通过。WASM 编译及 0132 角色权限和迁移往返通过。

## 2026-11-28 · AppSession 消息与持久化差量

- Rust `AppSession.im()` 挂接已有的 canonical 发送、私聊历史和 Updates 同步器。SDK 根据首轮差量是否在当前连接提交报告 `CaughtUp`。本地 SQLite 库按应用、票据及已验证的 Wire2 账号和设备隔离。
- RED 为真实 WSS 首连后等待 `CaughtUp` 超时。GREEN 使用两名正式种子账号、实际 OAuth、PG17 和 WSS 验证在线互发、已提交的 SDK 消息事件与离线五条补齐。断线后 PTS 保持，重连后 SQLite 的 PTS 恰好前移五条。历史接口调用前已验证五条本地记录。
- 本地合同覆盖 sealed 批次返回 9012 及解绑清理本地库。F5 8.1 和 F6 9.5、12.1 继续跟踪宿主演示与预发联调。离线发件箱继续由 F6 9.4 跟踪。 [Rust 接口与示例](../detailed-design/sdk/mp-sdk-core.md#rust-应用消息与断线恢复)
- PG17 非长连合同 17 项通过，带 IM 的原生 SDK 库和集成回归通过。WASM 在启用及未启用 SQLite 两种配置下编译通过。

## 2026-11-28 · 原生 Rust 应用离线发件箱

- `AppImSession.queue_message` 在 SQLite 提交 UUIDv7 和 canonical PLAIN 请求。原生发件箱按应用、Auth origin 及 Wire2 账号和设备隔离。新连接回放待发请求，遇到暂时错误保留原请求和 `random_id`。匹配的 Wire2 回执写盘后，`outbox_status` 才报告 `Sent`。
- RED 为真实 WSS 双账号用例在离线提交入口触发未实现。GREEN 验证断线入队 3 条、重连后收件方按序收到三次消息事件且每条在历史中只出现一次。相同 ID 重提保持回执，内容更改返回 409，网关拒绝会持久化错误码。PG17 非长连合同 17 项通过。
- 带 IM 的原生 SDK 回归 1,297 项通过，76 项沿用已有忽略设置。WASM SQLite 构建通过。
- F6 9.4 的 WASM 发件箱和宿主公开 `ImClient.send` 仍在跟踪。 [原生 Rust 发件箱示例](../detailed-design/sdk/mp-sdk-core.md#原生-rust-发件箱)

## 2026-11-28 · WASM IM 发件箱

- Web `MessagingClient.queueWire2Text` 和 `getWire2OutboxStatus` 把提交与回执持久化到 IndexedDB。Rust WASM 应用会话接入相同存储，与原生版共享 UUIDv7 幂等映射、重放和回执校验。
- RED 为 Chrome 缺少公开入队入口。GREEN 在真实 Chrome、Wire2 与 PG17 验证断线入队三条、整页刷新后依序恢复、两端账号隔离、重复提交复用回执、相同 ID 改变内容被拒和退出后关闭访问。服务端表中只有三条消息。
- 原生 SDK 回归 1,297 项与 PG17 应用凭据合同 17 项通过。现有 Wire2 收发及差量合同、WASM 应用会话编译、两份 TypeScript 声明检查通过。
- 宿主公开 `ImClient.send` 和应用会话的浏览器端到端联调继续跟踪。 [Web 发件箱示例](../detailed-design/sdk/mp-sdk-core.md#浏览器发件箱)

## 2026-11-28 · 原生宿主 ImClient 持久发送

- Swift、Kotlin 和 Dart 宿主接入 `configureOutbox`、`send`、`sendStatus` 和 `disconnect`。应用与宿主复用同一个 SQLite 队列实现。Dart 通过异步 C ABI 回调读取完整 64 位回执，回调期间保有 native 句柄。
- Rust 原生宿主使用真实平台 OAuth、WSS 和 PG17 验证断线入队三条、重建句柄后按序回放及 UUIDv7 重投复用回执。真实 Dart 与 Chrome 在正式 Wire2 网关上验证每条只写入一次。
- 原生 Core 1,297 项、FFI 145 项和 PG17 非长连合同 17 项通过。Swift 生成绑定通过类型与运行时 ABI 检查，Kotlin 生成挂起方法，WASM 编译通过。
- F6 9.4 完成。SDK 宿主演示、WASM `AppSession` 的独立端到端联调和预发验收继续跟踪。 [宿主发送示例](../detailed-design/sdk/mp-sdk-core.md#原生宿主-imclientsend)

## 2026-11-28 · 应用 IM 就绪事件

- Rust 应用会话可订阅当前票据的连接及同步状态，事件使用 `kind=readiness`。连接尝试、Wire2 状态变化、停止与差量提交唤醒订阅。重复快照合并，解绑、票据关闭或到期结束订阅。
- RED 在真实 WSS 入口触发未实现。GREEN 收到连接中、追平、断开和重连事件。在重连的 `CaughtUp` 到达时，五条离线消息已写入 SQLite。签名 HTTP 和单测覆盖双票据隔离、IM 未配置、到期及连接尝试取消。
- SDK 回归中的 `should_retry_the_bootstrap_page_after_a_new_wire2_message` 偶发读到落后一条的会话位置。独立工作树的父提交 `eb49ed7` 在六次套件运行中复现一次相同断言。现有快照竞态继续跟踪。
- 最终原生 SDK 回归 1,300 项、轻量设备会话 9 项、PG17 非长连合同 17 项通过。WASM 应用会话编译通过。
- F6 4.3 和 9.5 继续跟踪真实宿主桥接、重新认证时的模块门控以及预发验收。 [就绪订阅示例](../detailed-design/sdk/mp-sdk-core.md#rust-应用消息与断线恢复)

## 2026-11-28 · Wire2 快照竞态

- WAKEUP 发起首屏快照时，接收任务可先排入带新 PTS 和 SEQ 的 PUSH。提交前对比同应用、账号、设备与认证连接的已观察位置，再重取过时页面。
- 新增真实 WebSocket 用例复现首个会话事件提前发布。修复前消息位置为 `9007199254740999`，修复后第一条事件即为 `9007199254741000`，并包含正确未读数和置顶。原有 SQLite 重开用例与新增用例各连续通过 25 次。
- 原生 SDK 1,301 项通过，76 项按现有测试配置忽略。Wire2 套件 58 项通过，WASM 核心编译通过，本地 PG17 和 WSS 非长连合同 17 项通过。F6 9.5 的正式预发验收和宿主就绪桥继续跟踪。

## 2026-11-28 · Rust IM 会话加密模式门禁

- `AppSession::im_with_encryption` 在分配 IM 会话或申请凭据前拒绝 `E2ee`，返回 9012。默认 `im()` 和显式 `Plain` 使用同一票据的会话。
- 使用本地 PG17 和真实 WSS 测试首次连接前及 PLAIN 通道在线时的拒绝，确认旧入口仍复用已打开的连接。PG17 非长连合同 17 项、原生 SDK 1,301 项通过，WASM 核心编译通过。
- F6 9.6 继续跟踪其他宿主绑定入口。 [Rust 接口说明](../detailed-design/sdk/mp-sdk-core.md#im-凭据交换)

## 2026-11-28 · 平台应用 Wire2 设备令牌

- 正式设备令牌 RPC 使用当前 Wire2 平台授权，OAuth 路径同时复核访问令牌和设备会话。通道内续期后仍沿用原租户、应用、账号、设备及 Noise 连接。平台路径登记当前账号的设备端点。
- 真实 WSS 合同先轮换 OAuth，再走公开 RPC 登记和按当前设备注销。使用 `ab_im_app` 连接池，检查该设备的端点归属从一条变为零条。修复前分别观察到授权错误 3001 和 SDK 的空令牌校验错误。
- PG17 非长连合同逐项隔离运行，17 项通过。协议套件 438 项通过，WASM 核心和启用 ScyllaDB 的服务端编译通过。F6 9.7 仍跟踪应用 SDK 门面、宿主退出编排和平台 ScyllaDB 运行时验收。

## 2026-11-28 · 平台 Rust 宿主退出

- `AppImSession::register_push_token` 复用端点登记。设备绑定门锁协调登记和退出，`MpSdk::on_host_logout` 作废旧应用绑定、票据、OAuth 与设备会话缓存。临时 Wire2 通道用退出账号的设备授权移除其设备端点。
- 真实 WSS 验证原应用通道断开后仍可完成解绑，另一个账号可继续使用其端点。退出后旧句柄失效，重新绑定执行新的设备挑战和 OAuth 授权。网关不可达时 SDK 返回解绑错误，本地账号仍然退出。
- PG17 非长连合同 17 项、原生 SDK 1,301 项、轻量设备会话 9 项通过。WASM 核心编译通过。F6 9.7 继续跟踪独立原生平台宿主退出与平台 ScyllaDB。F6 4.9 继续跟踪宿主令牌更新及 Native 服务端退出。

## 2026-11-28 · 原生平台 ImClient 退出

- UniFFI `ImClient.fromPlatform` 保留平台授权来源。活跃会话的宿主退出按当前账号和设备解绑推送，随后关闭 IM 句柄。平台账号的服务端吊销由提供授权的宿主处理。
- RED 在真实 WSS 观察到旧的 `auth.logOut` 返回 503。GREEN 先登记 FCM 令牌，再退出并核对端点归属从一行降为零，旧句柄再次登记返回未初始化。
- PG17 非长连合同 17 项和原生 FFI 145 项通过，另有旧网关的真实 Wire2 退出恢复回归通过。F6 9.7 继续跟踪 Dart 平台凭据入口、平台 ScyllaDB 的运行时以及预发验收。

## 2026-11-28 · Dart 平台 IM

- Dart `ImClient.fromPlatform` 支持异步宿主签名。Rust 复用同一平台凭据交换和续期；退出、失败或释放句柄时关闭签名监听器。
- 实际 Dart 与真实 WSS 合同验证拒绝无效签名、随后建连、首次及续期签名、FCM 登记和退出解绑。受限 PG17 的设备归属从一条变为零，Dart 进程正常退出。
- PG17 非长连合同 17 项、FFI 146 项、Dart 包测试 18 项通过。使用确认过可加载的集成动态库完成验收，独立 macOS 调试产物出现 LINKEDIT 对齐问题。F6 9.7 仍跟踪平台 ScyllaDB、移动宿主与预发。

## 2026-11-28 · 平台推送端点后台确认

- 平台 Wire2 网关使用当前设备绑定复查登记 outbox。迁移 0133 仅向 `ab_im_app` 提供租户、协议应用、账号与设备的活跃状态查询。恢复任务沿用平台授权时钟。
- 真实 WSS 验证 OAuth 续期后登记、活跃端点经后台确认后仍保留，以及宿主撤销后的待处理端点被清理。旧实现的首次确认数为零。PG17 非长连合同 17 项、实际 Dart 回归和旧网关登记恢复回归均通过。
- PostgreSQL 与 ScyllaDB 联合特性编译通过。迁移哈希门禁、角色权限和迁移往返通过。Docker 本地 API 无响应，平台 ScyllaDB 运行时验收继续跟踪。

## 2026-11-28 · ScyllaDB 网关授权池

- 平台 Wire2 网关选用 ScyllaDB 仓储时，从现有 `DATABASE_URL` 建立 PostgreSQL 授权池。宿主推送凭据、审计与 PostgreSQL 就绪探针共用该池。PostgreSQL 仓储复用已有连接池。
- 启动选择合同先复现缺少授权池的错误，再对真实 PG17 成功执行查询，并验证已有连接池的复用。平台凭据和 WSS 非长连合同 17 项通过，关闭 IM 的服务端编译通过。
- Docker 本地 API 探活连续超时，尚未完成平台 Wire2 与真实 ScyllaDB 的端点登记、退出解绑及后台恢复验收。

## 2026-11-28 · Dart IM 加密模式门禁

- Dart `ImClient.fromPlatform` 接受可选 `encryption`，默认 `plain`。`e2ee` 在加载原生库、签名和交换凭据之前抛出 9012。
- RED 从公开入口触发未实现桩。GREEN 在未显式配置原生库时收到 9012，签名回调计数为零。定向测试 16 项通过，实际 Dart 使用显式 PLAIN 通过 PG17 与 WSS 的认证、续期、推送登记及退出合同。
- Dart 全套串行运行 181 项通过、19 项跳过、21 项失败。父提交在同一运行环境下复现全部 21 项失败。F6 9.6 继续跟踪 UniFFI 和浏览器宿主入口。

## 2026-11-28 · UniFFI 和浏览器 IM 加密模式门禁

- 完成 F6 9.6。核心统一拒绝 E2EE。Kotlin 和 Swift 的异步平台构造器在宿主签名和 OAuth 交换前返回结构化 9012。浏览器在处理凭据和替换连接前拒绝，并保留已连接的 PLAIN 会话。
- 原生 RED 触发未实现桩。浏览器 RED 的 `code` 为空，预期为 9012。GREEN 通过原生 FFI 147 项、Chrome 92 项、PG17 与 WSS 非长连合同 17 项以及生成后浏览器的令牌登记和退出合同。
- 生成的 Kotlin / JVM 和 Swift / macOS 绑定实际加载原生库并读到 9012。Android 和 iOS 真机验收继续按宿主联调任务跟踪。

## 2026-11-28 · SDK IM 模块迁移

- 按 D8 将客户端、协议适配、传输、对话、群组及应用会话移入 `im/`，原有 SDK 模块路径通过重导出继续提供同一类型。UniFFI 的源码监听指向迁移后的客户端文件。
- 五套上游属性测试改用 `im/` 的模块路径。连接状态属性恢复执行，用回环 TCP 和 WebSocket 检查连接、断开、重连、状态统计和对端接受次数。
- `cargo test -p mp-sdk-core --features im` 含文档测试 1,308 项通过，75 项已有忽略。F6 9.1 继续跟踪五套属性测试中七个历史忽略用例的可运行夹具及 Wire2 契约。
- 核心 SDK 的无 IM 与 IM + P2P 构建、UniFFI、WASM 均通过。Chrome 92 项通过，平台应用会话经真实 PG17 与 WSS 完成凭据交换、连接、离线恢复及解绑回归。

## 2026-11-28 · IM 连接重试与浏览器握手取消

- 恢复传输重试属性。RED 在初始退避 216 ms、上限 100 ms 时超过上限。修复从首次重试应用上限，按预算结束尝试。真实回环 WebSocket 验证 503 后在预算内完成升级与二进制收发。
- Chrome 的停滞握手 RED 达到外层超时。修复复用 SDK 计时器，并在连接调用结束时取消未完成握手。测试确认两次尝试对应两次关闭，同一时刻最多一个握手。
- 原生 SDK 含文档测试 1,310 项通过、74 项已有忽略。Chrome 绑定 92 项及停滞握手回归通过。重新生成的 Web SDK 通过真实 PG17/Wire2 的推送令牌登记、退出和离线发件箱合同。F6 9.1 仍有六个历史属性用例待迁移。

## 2026-11-28 · Wire2 断线后消息交付属性

- 恢复 `property_message_delivery_continuity`。回环 WebSocket 使用真实 Noise 握手和独立收发账号。夹具选定一条消息，在提交后断开而不发回执。
- SDK 维持 `Queued`，重开 SQLite 后按相同信封和 `random_id` 重试并收下原位置。收件方读取历史确认丢回执、离线入队与重连后发送的消息内容和顺序正确，每条只有一次。额外三组随机种子各 20 个样本通过。
- 原生 SDK 含文档测试 1,311 项通过、73 项已有忽略。真实 PG17 的发送、幂等及离线差量合同 19 项通过。F6 9.1 还有五个历史属性用例待迁移。

## 2026-11-28 · IM 连接韧性与断开状态

- 恢复 `property_connection_resilience`。回环服务让首选 WebSocket 耗尽尝试预算，按配置验证失败或回退 TCP。远端主动关闭后再次连接，校验收发、公开状态以及准确的重试和回退计数。
- RED 复现一次 HTTP 503 后 `disconnect()` 返回成功但状态仍为 `Failed`。修复同一次状态更新中移除当前载体并发布 `Disconnected`。Chrome 验证超时后的显式断开状态。
- Wire2 发件箱用例拒绝多次重连升级，随后完成同设备认证、保持原消息 ID 和顺序。另三组随机种子各 20 个样本通过。原生 SDK 含文档测试 1,312 项、Chrome 93 项、真实 PG17/WSS 非长连合同 17 项通过。F6 9.1 还剩四个历史消息客户端属性用例。

## 2026-11-28 · IM 平台传输选择

- 恢复 `property_platform_appropriate_transport_selection`。20 个随机样本验证原生通用 TCP 回环收发，以及不指定载体时通过 WebSocket 完成 Wire2 认证、消息发出与收件方读取历史。
- RED 复现 WebSocket 升级收到 HTTP 503 后经 TCP 回退返回成功。Wire2 WSS 配置现在固定 WebSocket 并传回升级错误，显式选择 TCP 时在建连前返回配置错误。
- 原生 SDK 含文档测试 1,313 项通过、71 项已有忽略。Chrome 94 项通过。PG17/WSS 非长连合同 17 项通过，使用本次 Web SDK 产物的真实网关令牌登记、轮换及退出注销合同也通过。F6 9.1 剩三个历史消息客户端属性用例，分别覆盖 API 可用性、设备管理和身份认证。

## 2026-11-28 · Wire2 身份认证属性

- 用真实回环 WebSocket 与 Noise 端点恢复 `property_authentication_api_integration`。同设备先验证首次凭据拒绝，再使用有效凭据认证。拒绝续期后保留原会话和恢复令牌，成功续期时保留 Noise 通道并使用网关确认的新有效期和恢复令牌。默认及额外三个固定种子各 20 个样本通过。
- RED 复现客户端进入 `Error` 后，仍因握手已派生设备号而返回认证会话。会话查询现于同一状态读锁内验证 `Authenticated` 并读取会话标识。
- 原生 SDK 含文档测试 1,314 项通过、70 项已有忽略。协议客户端单测 261 项、Chrome WASM 绑定 92 项及真实 PG17/WSS 非长连合同 17 项通过。F6 9.1 还有 API 可用性与设备管理两个历史属性待迁移。

## 2026-11-28 · Wire2 设备管理与断开状态

- 恢复 `property_device_management_api_consistency`。每个样本三次回环认证，确认同钥重建时设备号一致，换钥后设备号变化。显式断开后检查传输与协议状态、会话、恢复令牌和缓存授权。默认及额外三个固定种子各 20 个样本通过。
- RED 复现传输层已断开、Wire2 仍报告 `Authenticated`。现在关闭会话会发布 `Disconnected`，同时保留设备号。单测覆盖已进入接收循环的晚到 `SESSION` 无法恢复旧会话。
- 原生 SDK 含文档测试 1,315 项通过、69 项已有忽略。协议客户端单测 262 项、Chrome WASM 绑定 92 项和真实 PG17/WSS 非长连合同 17 项通过。本次生成的 Web SDK 已通过真实网关上的令牌轮换及退出注销合同。F6 9.1 还剩 API 可用性一个历史属性待迁移。

## 2026-11-28 · IM API 可用性与 F6 9.1 验收

- 恢复 `property_api_exposure_and_functionality`。两个并行的回环 Wire2 客户端分别认证，接收方先经实际协议 RPC 建立同步基线。用例检查发送回执、实时 `NewMessage` 回调、SQLite 提交、SDK 与协议历史页一致性及断开后会话授权失效。默认与额外三个固定种子各 20 个随机样本通过。
- `cargo test --locked -p mp-sdk-core --features im` 通过 1,316 项，68 项为其他既有忽略。消息客户端 4 项、消息回调 8 项、连接韧性 5 项、连接状态回调 14 项及跨设备同步 4 项全部通过。真实 PG17/Wire2 的发送、幂等、历史、离线补齐与 SDK 合同 19 项通过，含本次生成的 Chrome Web SDK。
- F6 9.1 已验收。后续 IM 条目继续按各自的集成与预发证据关闭。

## 2026-11-28 · 浏览器平台 IM 凭据与续期

- 新增 `MessagingClient.configureProtocolRuntimeFromPlatform`。浏览器宿主提供设备会话、可选小程序访问令牌、Noise 私钥及异步设备签名回调。入口复用核心凭据交换、WSS 固定公钥与续期。浏览器两条入口共用差量、IndexedDB 发件箱和更新监听装配。
- RED 在 Chrome 捕获公开入口未实现。GREEN 检查 63 字节签名在发送 HTTP 前被拒绝。生成的 TypeScript 声明含签名回调及 PLAIN/E2EE 参数。本次 Web 产物在 Chrome 连本地真实 Auth 和 PG17/WSS 网关，首次认证后在原连接续期并登记推送令牌，断开后签名停止。PG17 保存的恢复快照包含续期有效期。
- 原生 SDK 1,316 项、Chrome WASM 93 项及真实 PG17/WSS 非长连合同 17 项通过。使用本次生成 Web 产物的既有 Wire2 凭据入口也通过发件箱、推送令牌轮换与退出回归。
- F6 9.2 继续跟踪 F5 staging 合同。F5 6.2 的脚本已通过本地真实 Auth、PG17 和 WSS 验证。 [G3 运行入口](../detailed-design/ops/deployment.md#32-预发-im-收发验收)

## 2026-11-28 · Wire2 排空后的 PUSH 恢复位置

- RED 在累计确认 32 个 PUSH 后收到 `GOAWAY(SERVER_DRAINING)`，下一次 msg3 上报 0。通道分离现先记录 PUSH 接收位置。服务端排空、底层读取失败及显式协议重连复用该操作。
- GREEN 验证真实 Noise 记录中的累计 ACK、重连 msg3 上报 32 和恢复令牌轮换。协议客户端 263 项、原生 IM SDK 1,316 项通过。 [问题记录](../bugfix/BugFix-20261128-im-resume-push-position.md)

## 2026-11-28 · 应用公开 IM 就绪态长连

- `AppSession` 通过本地真实 OAuth、PG17 与 WSS 首连并观察 1,200 秒。240 次检查、公开就绪订阅及续期回执均为 `Online/CaughtUp`。900 秒凭据在原 Noise 通道上续期一次，读取到轮换的小程序访问令牌。解绑后就绪订阅返回 9010，WSS 连接关闭。用例总耗时 1,201.15 秒。
- 短周期 CI 合同使用 121 秒凭据触发提前续期。PG17 合同 18 项和 CI 配置测试 6 项通过。F6 9.3 继续跟踪应用运行时断线恢复与 F5 6.2 预发回执。 [运行命令](../detailed-design/sdk/mp-sdk-core.md#rust-应用消息与断线恢复)
- 2026-12-02 核对本机 Docker G3 回执和后续应用会话恢复记录，F6 9.3 的依赖及验收均已完成。恢复用例验证断链后兑换一次性令牌、保留账号与设备、及时续期，并恢复 `Online/CaughtUp`。 [Docker G3 回执](../gates/evidence/f5-local-docker-20261201/receipt.json)
- 2026-12-02 用本机 Auth、PostgreSQL 和 Wire2 WSS 复验 SDK 凭据及离线恢复。四种凭据入口和两个原生恢复用例通过。结合本机 Docker 的 G3/G4 回执，完成 F6 9.2 和 9.5。 [复验回执](../gates/evidence/f6-local-wire2-credentials-catchup/receipt.json)

## 2026-11-28 · 应用 Wire2 断线恢复

- RED 在真实 WSS 断链后复现同一票据重新认证但未兑换恢复令牌。续期补测复现旧会话只剩 70 秒，新运行时仍按新凭据寿命计时。GREEN 通过 PG17 原恢复记录兑换，核对新 Noise 通道的账号和设备、提前续期回执及 `Online/CaughtUp`。协议测试验证跨账号重开时 msg3 只发送新凭据。
- Wire2 客户端 264 项、原生 SDK 1,316 项和 CI 单线程配置下 PG17 合同 19 项通过。WASM IM 编译通过。F6 9.3 的正式回执依赖 F5 6.2 预发。 [问题记录](../bugfix/BugFix-20261128-im-app-wire2-resume.md)

## 2026-11-28 · Wire2 恢复后的离线差量

- 两名种子账号通过 `AppSession.im()` 完成线上互发。TCP 转发器只切断收件端，发件端保持在线并提交五条有连续会话序号的消息。离线期间收件端 SQLite 游标保持原位。
- 同一票据兑换原恢复令牌并收到 `CaughtUp` 后，立即读取 SQLite 得到五条连续记录及 PTS 增量 5。历史读取验证倒序与去重，临近到期的恢复会话续期合同继续通过。F5 8.1 和 F6 9.5 的预发证据继续跟踪。
- CI 单线程配置下 PG17 合同 19 项通过，两项长连专项仍按原配置单独运行。回执为 `APP_IM_RESUME_DIFFERENCE_PASS online_messages=2 offline_messages=5 pts_delta=5`。F5、F6 OpenSpec 严格校验通过。

## 2026-11-28 · 宿主桥信封与启动票据

- RED 缺票据信封触发 `validate the bridge envelope` 的未实现桩。GREEN 验证缺票据返回 1302、512 KiB UTF-8 边界、非法及重复元数据、UUIDv7、顶层 snake_case 和原样传递的嵌套值。
- Rust `MpSdk::authorize_bridge_call` 复用已签发的本地启动票据。签名 HTTP 合同覆盖三方 appId 一致、可省略宿主 appId、伪造 appId、不同 SDK 实例和关闭后的票据。失败体与四条安全日志均通过脱敏断言。F7 5.1 完成，`bridge_invoke` 路由及 `MPUpdate.onEvent` 各宿主绑定接线继续跟踪。
- 原生 IM SDK 1,321 项通过，68 项为既有忽略。WASM IM 编译和 F7 OpenSpec 严格校验通过。 [桥协议与调用示例](../detailed-design/sdk/ext-bridge-protocol.md#3-统一信封)

## 2026-11-28 · Rust MPUpdate 就绪事件

- RED `MPUpdate.watch` 触发桥路由未实现桩。GREEN 经实际 `bridge_invoke` 校验信封和平台 appId，只允许已绑定票据注册。两个同 appId 的容器各自收取 `sub`、快照和连续编号。跨票据 unwatch 保留原订阅，票据关闭发送 `end`，跨线程幂等取消唤醒等待。
- 受限 PG17 和真实 WSS 的两账号断链合同同时检查桥事件。收件端从 `Online/CaughtUp` 进入 `Offline/Recovering`，同票据重连后恢复 `Online/CaughtUp`，解绑后输出 `end`。五条离线消息的 SQLite 与 PTS 断言继续通过。网关强制关闭阶段复现已有的 Actix `no reactor running` 日志。 [桥事件 API](../detailed-design/sdk/ext-bridge-protocol.md#mpupdate)
- 原生 IM SDK 1,323 项和 PG17 合同 19 项通过，WASM IM 编译通过。F7 5.3 的 Rust 路由验收完成，F7 5.6 的平台回调和非就绪事件背压继续跟踪。

## 2026-11-28 · IM 网关关停与恢复快照

- RED 在客户端仍认证时强制停止真实 WSS worker。Actix `stopped` 报无 Tokio reactor，等待 PG17 恢复快照超时。
- GREEN 使用协议服务持有的 Tokio executor 执行断开清理，并跟踪已接收连接直到清理任务完成。HTTP 停止后主进程最多等五秒。合同在收尾后直接查到原恢复令牌对应的 PG17 行。 [问题记录](../bugfix/BugFix-20261128-im-gateway-shutdown-resume.md)
- PG17 合同 20 项、WebSocket 单测 197 项通过。两组严格检查日志均无后台 panic。普通断线的恢复令牌兑换、五条消息补齐和桥就绪事件继续通过。

## 2026-11-28 · 浏览器宿主 WASM 门面

- RED 由 Chrome 调用新 `create` 入口，命中未实现桩。GREEN 构建 `--no-default-features --features host`，`wasm-pack test --headless --chrome` 两项通过。默认 WASM 产物继续供旧 Web IM 调用方使用。
- `host,client-storage-indexeddb` 的生成产物通过 Chrome、真实 OAuth、PG17 和 WSS。分发接口用本地夹具发出票据。Chromium Web Crypto 完成设备挑战、Wire2 凭据证明两次签名。桥验证 appId 不匹配返回 1302 和原请求 ID，收取五个事件包，覆盖离线、首连同步与票据关闭 `end`。
- 含旧 Web IM 的 Chrome 回归 132 项通过，1 项文件后端集成为既有忽略。旧 `MessagingClient` 的平台凭据签发、续期与推送登记另经真实 OAuth 和 PG17/WSS 验证。
- F6 7.6 完成。F7 9.1 由 `@mp/host-web` 接入 dimina 生命周期与可信 appId。 [Web API 与示例](../detailed-design/sdk/bindings.md#5-webwasm-bindgen)

## 2026-11-28 · dimina Web 就绪桥注册

- RED 两项 Vitest 均命中未实现入口。GREEN 由 `@mp/host-web` 在加载 WASM 后注册 `MPUpdate` 和限定 API，并经 `this.appId`、`launchFor(this)` 传递可信容器身份。定向校验覆盖同一 appId 的不同票据，以及取消后丢弃排队回调。
- 适配器复用 dimina 现有 `_handleExtCall` 转换回调和清理订阅。已核对本地 dimina 源码的自定义 API 优先、扩展同步派发及 `extOffBridge`/销毁时的清理路径。包构建、类型校验及六项 Vitest 通过。
- F7 9.1 已完成 `MPUpdate` 接线。完整目录依赖 F7 1.3。F7 9.2 继续接入清单预取、票据注入及 Web 容器生命周期。

## 2026-11-28 · Web 小程序受控启动

- RED 五项 Vitest 到达未实现入口。GREEN `startMiniProgram` 按规范 appId 请求清单，校验 `webBaseUrl`，把票据注入容器启动参数，处理同 appId 重开和销毁撤销。下架 `keep` 和 `uninstall` 返回 9018，后者清除 dimina 的会话存储记录。
- 11 项 Vitest、生成的 WASM 与实际 dimina 声明交叉类型校验通过。Playwright 用 Chrome 加载编译后的小程序和真实 dimina worker，验证 `wx.getLaunchOptionsSync()`、清单查询参数、销毁后 1302、地址栏隔离和两种下架动作。分发由本地 HTTP 夹具提供。F7 9.2 完成，正式预发端到端继续由 E-HOST 跟踪。

## 2026-11-28 · 跨端桥事件目录

- RED 校验契约三项失败在未实现入口。GREEN JSON Schema 和协议文档交叉校验覆盖 8 个模块的 80 个限定事件、12 个失败样本。失败文本负例覆盖票据、虚拟路径、macOS 路径与 Windows 路径。
- 同一目录生成 Rust、Kotlin、Swift、ArkTS、TypeScript 清单。五端事件名相等、重复生成字节一致，手改产物被识别。Rust/WASM 的脱敏错误名和 Web `MPUpdate` 注册已使用生成目录。 [目录与命令](../../sdk/tests/bridge-fixtures/README.md)
- F7 1.1–1.3 完成。F7 1.4 的独立 CI 作业已接线，远端负例 PR 继续跟踪。Rust 事件分发的 feature、能力与未实现门控由 F7 5.4 验收。

## 2026-11-28 · Rust 桥事件门控

- RED 在默认构建调用 `MPMedia.animationLoad`，实际返回 `not_implemented`，预期 `not_compiled`。GREEN 后一次性调用和订阅复用生成目录，按信封、票据、feature、能力和处理器顺序分派。握手保留已编译模块的版本发现路径。
- 默认、最小 `updates,native-tls` 和扩展 `im,im-group,p2p,animation` 组合各通过 13 项签名 HTTP 测试。夹具校验覆盖 77 个待实现事件。新生成的 WASM 在 Chrome 与真实 dimina 流程中准确返回未编译、未实现和未知事件。F7 5.4 完成。 [错误记录](../bugfix/BugFix-20261128-bridge-event-gates.md)

## 2026-11-28 · 桥握手和票据版本查询

- RED 签名 SDK 调用握手得到 9012，PG17 分发合同得到空版本号。GREEN 后 `__hello` 读取编译模块、票据能力和宿主平台。共同的 `mp-contract` 构建元数据供 SDK 和服务端使用。
- 启动回执携带所选槽位的版本号和版本名，Rust SDK 按票据保存版本与宿主场景。14 项签名 HTTP 合同和稳定版/候选版的真实 PG17 与 Redis 合同通过。服务端版本门禁两项通过。
- Web 宿主按 WASM 实际编译的模块注册生成事件。12 项 Vitest、WASM Chrome 测试及 Playwright 通过。编译后的小程序在真实 dimina worker 中调用握手和版本查询。F7 5.5 和 9.1 完成，9.3 的全量 Web 桥样本继续跟踪。 [问题记录](../bugfix/BugFix-20261128-bridge-launch-release.md)

## 2026-11-28 · Chrome 桥事件矩阵

- 80 个事件遍历默认 Web 和 file 构建。分别有 17、27 个由实际 dimina worker 调用。浏览器 WASM 入口覆盖其余事件的编译 feature 和未实现状态。绑定通过临时 Ed25519 密钥签名，Auth 夹具验证挑战证明。
- Worker 核对 3004 能力拒绝、未绑定 9011、票据和 appId 不符、旧桥版本及超大载荷。就绪订阅初值含实际能力，重复取消后只为仍活跃的监听发送 `end`。旧分发回执的版本查询合同也通过。
- F7 9.3 仍跟踪 9015 及未实现的业务失败路径，路径校验由 F7 5.7 跟踪。 [运行命令](../../sdk/platforms/web/README.md)

## 2026-11-28 · F7 5.7 虚拟路径校验

- RED 已审批的小程序传入绝对路径得到 9012。GREEN 后桥在票据、feature 和能力门控后检查本地文件字段，非法路径返回脱敏的 1103。默认使用 `difile://`，可信宿主可配置与 dimina 一致的自定义前缀。
- 默认 Rust 构建 16 项、最小构建 14 项签名合同通过。带 file 的 WASM 在真实 Chrome 和 dimina worker 上核对五类路径拒绝及有效自定义前缀。F7 5.7 完成。F7 5.6 和 9.3 继续跟踪订阅背压和业务响应。 [问题记录](../bugfix/BugFix-20261128-bridge-virtual-path.md)

## 2026-11-28 · F7 2.1–2.2 小程序 JS 包和字段转换

- `@mp/miniapp-sdk` 加入 pnpm 工作区，生成 ES2017 的 CJS、ESM 及类型声明，包含兼容层构建入口。Dimina 随附源码编译出的 QuickJS 实际载入两个 ESM 入口，Node 加载 CJS 主入口。
- JS-02 / JS-08 在显式桩上失败，实现后通过。转换保持 Store 值、请求体及 HTTP 头键名，授权和网络请求按事件处理约定别名。F7 2.1、2.2 完成，下一阶段接入标准错误及双风格调用。 [本地验收](../../sdk/miniapp-js/README.md)

## 2026-11-28 · F7 2.3 标准错误及双风格调用

- JS-01 先在显式桩上失败。补充验证发现应用自己的异步回调拒绝会被 Vitest 报为未处理拒绝。实现后 Promise 与回调共享错误字段，回调模式按顺序调用结果回调和 `complete`，应用抛错在宿主控制台报告。
- Vitest 三项、TypeScript、ES2017 双格式构建和 QuickJS 产物烟测通过。F7 2.3 完成，2.4 继续接入启动票据和版本握手。 [小程序错误契约](../detailed-design/sdk/miniapp-js-api.md#3-调用风格与错误)

## 2026-11-28 · F7 2.4 启动票据与桥版本握手

- JS-07 先在显式桩上失败。实现后并发调用共用一次 `MPAuth.__hello`，从 dimina 读取 appId 和 `__mpt`，为每个请求生成独立 UUIDv7，并在双方支持的桥版本上调用限定事件。
- 五项 Vitest 用例覆盖 9013、9014、无票据和调用方尝试覆盖信封；TypeScript、ES2017 构建与裸 QuickJS 的模拟桥调用通过。F7 2.4 完成。模块订阅和公共 `mp.ready()` 继续由 2.5、2.6 跟踪。 [协议](../detailed-design/sdk/ext-bridge-protocol.md)

## 2026-11-28 · F7 2.5 小程序订阅多路分发

- JS-04 在显式桩上失败。进一步复现宿主在一个批次发送 `watch` 回执与初始事件时，后续监听会丢失首帧。实现后每模块复用一个 `extOnBridge`，只发送 `watch`/`unwatch` 并按 `sub`、`seq` 分派。
- 八项 Vitest 通过。夹具核对 9015 只重建溢出的订阅、取消时释放迟到的 `sub` 及 `extOffBridge` 零调用。F7 2.5 完成。Rust 原生队列及全量 Web 验收仍由 5.6、9.3 跟踪。 [任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

## 2026-11-28 · F7 2.6 公共 SDK 与 Web 启动发现

- 公共入口接入 `mp.ready()`、`mp.env`、`mp.canIUse()` 和 `auth.login`。无票据时 readiness 返回不可用且零桥调用，登录返回 9012。
- Chrome RED 中公共 `mp.ready()` 未获得账号 appId。GREEN 后 Web 启动器随票据注入规范 `__mpa`，真实 Dimina worker 完成公共握手并转发登录。其余公共模块映射继续在 F7 2.6 跟踪。 [问题记录](../bugfix/BugFix-20261128-public-miniapp-web-account-id.md)

## 2026-11-28 · F7 2.6 认证、Store 和 IM 会话接口

- RED 依次验证公开授权、Store 写入和 IM 会话在显式桩上失败。GREEN 后公开方法转换协议字段，Store 值保持原样，IM 绑定会话 ID，消息发送会生成或沿用调用方提供的消息 ID。
- 十三项 Vitest 和 QuickJS 公共入口实跑通过。客服和通知暂以共享桥夹具验收，宿主业务处理器继续由宿主集成跟踪。 [调用示例](../../sdk/miniapp-js/README.md)

## 2026-11-28 · F7 2.6 文件和受信请求任务

- 文件 API 在发送上传或下载请求前建立任务订阅，进度只发给任务监听。取消后释放订阅并以任务 ID 调用宿主 `abort`。受信请求改名 `header`、`timeout`，请求体原样透传，域名和令牌策略仍由宿主执行。
- 十六项 Vitest、类型检查与 QuickJS 构建验收通过。文件和请求的业务结果当前由夹具提供。顺带修复一次性调用被登记为常驻回调，Chrome 的真实 worker 已回归。 [回调记录](../bugfix/BugFix-20261128-bridge-disposable-callbacks.md)

## 2026-11-28 · F7 2.6 媒体、P2P 和埋点接口

- RED 的媒体、P2P、埋点用例在显式桩上失败。GREEN 后媒体异步任务按宿主 ID 接收终态，取消时处理迟到的宿主任务；P2P 用连接 ID 发送、用 peer ID 断开，Web 本地返回 9012；埋点 `flush` 等待已发出的入队确认。
- 二十项 Vitest、TypeScript 与 QuickJS 通过。该阶段覆盖 JS 映射和夹具中任务生命周期。F7 2.6 继续跟踪群会话打开的协议映射。 [调用契约](../detailed-design/sdk/miniapp-js-api.md)

## 2026-11-28 · F7 2.6 群会话协议映射及公共入口验收

- RED 中 `MPIM.groupOpen` 被识别为 9013 未知事件。将该操作加入共享目录并生成五端事件表后，默认 SDK 返回 `not_compiled`，使用 `im-group` 时返回 `not_implemented`。群会话 JS 夹具验证每次消息发送使用宿主签发的会话 ID。
- 二十一项小程序 Vitest、十七项原生签名合约、`im-group` 构建的专用门控、QuickJS 和 Chrome 的 81 事件入口回归通过。公共 API 的无票据路径覆盖各模块，F7 2.6 完成。群会话实际签发及其他宿主处理器按剩余业务任务验收。 [任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

## 2026-11-28 · F7 2.7 wx 兼容层

- 二十三项 Vitest 通过。普通启动七个接口精确回退，设备权限走原方法，平台调用保留 wx 回调和错误前缀。`getSetting` 合并设备权限和平台 scope。
- QuickJS RED 发现构建入口重复生成错误类。GREEN 后共享一次握手和同一个 `MpError`，真实 Chrome 验证兼容安装及宿主错误回传。F7 2.7 完成，真实授权码兑换仍按 JS-06、BR-05 验收。 [打包回归记录](../bugfix/BugFix-20261128-wx-compat-shared-sdk.md)

## 2026-11-28 · F7 2.8 小程序包体积门禁

- 新增模块子路径和共享运行时。ESM gzip 为核心 3864 B、完整 15668 B，CommonJS 为 3994 B、17323 B。CI 按 8192 / 18432 B 门禁写出作业摘要。RED 从未实现脚本开始，GREEN 验证两个超限分支均报告失败并返回退出码 1。
- 实际打包图核对 file-only 只加载文件接口与运行时。二十三项 Vitest、Node CJS 和 QuickJS 通过，Chrome 回归小程序入口、共享实例和 81 个桥事件路由。F7 2.8 本地验收通过。GitHub Actions 返回 `sdk.yml` 为 `disabled_manually`，推送 `166c9c99` 后没有运行记录，远端作业验收继续保留。 [本地命令](../../sdk/miniapp-js/README.md)

## 2026-11-28 · F7 3.1 本地宿主分发服务

- F3 的启动和清单样本由回环 HTTP 服务直接读取。服务生成测试票据，清单记录实际 zip 的长度和 SHA-256，并指向同一个服务的 Web 编译资源。支持正常、拒绝保留、下架卸载与断开四种场景。
- Node RED 在显式桩上失败，GREEN 覆盖全部路由及场景切换。独立 CLI 用 `curl` 读取真实编译示例和 zip，核对下架与离线恢复。F7 3.1 完成。 [使用说明](../../examples/host-demo/mock-dist/README.md)

## 2026-11-28 · F7 3.5 Web 宿主演示

- 新增可编译的示例小程序和 Web 宿主入口。同源分发服务提供临时凭据、清单、Web 资源和 WASM，宿主复用正式 `createMiniProgramWebHost`。
- Playwright RED 在显式桩上失败；启动联调发现 Host Key 字母表不符。GREEN 后真实 Chrome 完成登记、启动检查、拉清单与渲染，示例取得启动参数。随后验证关闭并在下架模式拒绝再次启动。F7 3.5 完成。 [运行说明](../../examples/host-demo/web/README.md)

## 2026-11-28 · F7 6.3 离线启动决策

- RED 在真实签名启动、关闭票据和断开分发后得到网络错误。GREEN 后原生文件和 IndexedDB 加密保存同一设备的最近在线决策。离线允许生成新的本地票据，原授权和 24 小时窗口共同限制有效期。永久拒绝按规范应用和已知别名恢复。
- Rust 覆盖 20 小时放行、25 小时拒绝、30 天下架仍拒、重启和设备隔离。Chrome 使用编译后 WASM、IndexedDB 与真实 Dimina 验证断开分发后的 Web 启动和持续下架拒绝，测试保留独立资源路由可达。F7 6.3 完成。 [回归记录](../bugfix/BugFix-20261128-offline-launch-cache.md)

## 2026-11-28 · F7 6.4 宿主启动拒绝

- RED 覆盖 Rust 宿主拒绝映射的显式桩及 Web 错误字段缺失。GREEN 后 Rust 返回结构化 `LaunchRefused`，Web 启动入口抛出同名 9018。桥事件表和带合法票据的请求均验证拒绝仅交给宿主。
- 183 项 Rust 单测、20 项签名集成、13 项 Web 单测及类型检查通过。Chrome 的两项桥合约和一项示例通过，覆盖保留清单、卸载清单和断开分发。F7 6.4 完成。 [回归记录](../bugfix/BugFix-20261128-host-launch-refusal.md)

## 2026-11-28 · F7 6.5 宿主接入指南

- 指南说明启动入口、票据生命周期、离线包选择和卸载动作。Rust 示例从文档原文进入 SDK doctest，macOS 上四项 doctest 均通过。示例使用注入的卸载回调，移动端容器验收按各自任务保留。F7 6.5 完成。 [接入指南](../detailed-design/sdk/host-launch.md)

## 2026-11-28 · F7 5.2 票据表回查与撤销

- RED 在缓存写入失败后的签名下架合约得到空 `app_id`。GREEN 后票据表原子回查规范 ID 并撤销同应用票据，宿主可定位卸载目标。183 项单元、21 项签名集成、重新编译的 WASM 与三项 Chrome 测试全部通过。F7 5.2 完成。 [回归记录](../bugfix/BugFix-20261128-launch-alias-revocation.md)

## 2026-11-28 · F7 5.6 就绪订阅背压

- RED 在有界入队桩失败。GREEN 后账号转换按序进入 `MPUpdate` 订阅，进度可合并。签名绑定合约验证 256 条容量边界、单次 9015、原回调重建和票据关闭后的结束。随机操作验证 watch 守恒。重新构建的 WASM 通过三项 Chrome 回归。
- F7 5.6 继续跟踪其他模块生产者和 3801 流内错误。 [回归记录](../bugfix/BugFix-20261128-readiness-subscription-overflow.md)

## 2026-11-28 · F7 5.6 BR-10 IM 连接监听

- RED 在已绑定容器调用 `MPIM.watch {}` 时返回 9012。GREEN 后监听取得连接初值，平台拒绝凭据时，当前票据通过 `MPIM.onEvent` 收到结构化 3801。原生合同验证第二张票据保持隔离。真实 Chrome 和 Dimina worker 验证未绑定的 9011 走一次性失败回调、已订阅的 3801 走流内回调。
- 会话消息与其他模块的事件接线继续由 F7 5.6 跟踪。 [回归记录](../bugfix/BugFix-20261128-im-bridge-credential-denial.md)

## 2026-11-28 · F7 5.6 账号和授权监听

- RED 在有效启动票据调用 `MPAuth.watch` 时返回 9012。GREEN 后启动即可注册，监听当前绑定和实际 SDK grant，涵盖 scope 到期和确认撤销。限定票据的 scope 与账号代次，Rust 单测核对旧账号排队事件作废。
- Chrome 的 81 事件路由回归新增绑定前后账号快照和重复取消。Rust 签名合约核对同应用两个票据的过滤与撤销通道。 [回归记录](../bugfix/BugFix-20261128-auth-bridge-changes.md)

## 2026-11-28 · F6 6.2 上传队列限额

- RED 在同一 SQLite 应用队列接受了 52 个并发上传。GREEN 在入队与重试统一返回 9017，持久化确认后才接收任务或释放待执行名额。SQLite 重开仍计算暂停的上传，另一应用保持独立。
- 启用 IM 的 1,072 项 Rust 单测、41 项队列和 4 项 FileManager API 测试通过，分片恢复夹具、WASM 构建和两项 Chrome 回归通过。真实后端测试已编译，进程中断续传与 Web 独立队列接线继续跟踪。 [回归记录](../bugfix/BugFix-20261128-upload-queue-limit.md)

## 2026-11-28 · F6 6.2 满额分片续传

- RED 满额重开时原任务恢复返回 9017。缓存恢复在原有的子任务上重建请求，保留分片会话、占用名额及首片 ETag。旧实例的相同暂停快照停止重复写入。
- SQLite 合约覆盖同长度内容改动、只传缺失两片及父任务保持终态。 [回归记录](../bugfix/BugFix-20261128-cached-upload-reuse-slot.md)

## 2026-11-28 · F6 6.2 进程中断续传

- 独立 SDK 进程经本地 HTTP 发送首片，收到 ETag 后写入 SQLite，第二片仍在途时以 SIGKILL 终止。重开同一应用的磁盘缓存与 SQLite 后自动恢复原任务，只刷新并 PUT 第 2、3 片，首片 ETag 和分片会话 ID 均保留。
- 1,073 项启用 IM 的 Rust 单测、41 项队列测试、4 项 FileManager API 测试及 OpenSpec 严格校验通过。文件控制面使用 RPC 夹具。真实后端验收和 Web 独立队列继续由 F6 6.2 跟踪。

## 2026-11-28 · F6 6.2 Web 直接传输限额

- RED 在 Chrome 重开 IndexedDB 后发现第 51 个上传仍返回任务 ID。GREEN 后每个数值应用 ID 独立调度和恢复。Chrome 合同验证取消释放、重试返回 9017 及其他应用独立执行。
- Chrome 全量 WASM 库 94 项测试和 OpenSpec 严格校验通过。Web 高层资源上传及跨页面分片续传继续由 F6 6.2 跟踪。 [回归记录](../bugfix/BugFix-20261128-web-upload-queue-limit.md)

## 2026-11-28 · F6 6.2 Web 资源上传限额

- RED 在 Chrome 中用 50 项直接上传占满队列，视频资源上传仍返回任务 ID。GREEN 后直接上传和资源上传共用应用额度。混合队列合同验证两种入口均受限、在途资源取消释放名额、取消后的恢复重新申请名额。
- 高层任务的 IndexedDB 归属、查询和操作按应用隔离。原资源恢复测试清除内存快照后从 IndexedDB 重载。95 项 Chrome WASM 测试和 OpenSpec 严格校验通过。浏览器跨页面配额事务、分片续传及真实后端运行验收继续跟踪。 [回归记录](../bugfix/BugFix-20261128-web-resource-upload-queue.md)

## 2026-11-28 · F6 6.2 浏览器跨页面额度

- RED 在两个同源 Chrome 页面各自恢复 49 条上传时，两边都抢到最后名额。GREEN 将查额度和写任务及请求放在同一个 IndexedDB 事务。取消提交后，用重试和另一页面的新入队再次竞争最后名额，两轮各只接受一项。
- 任务恢复仅重建当前页面的观察状态。迟到的上一代快照不能重开已释放的名额。95 项 Chrome WASM 库测试通过，现编译绑定的双页面合同连续通过三次。浏览器分片续传与真实后端运行验收继续由 F6 6.2 跟踪。 [回归记录](../bugfix/BugFix-20261128-web-upload-atomic-admission.md)

## 2026-11-28 · F6 6.2 浏览器直接上传续传

- RED 在服务端分片阈值为 1 字节时，Chrome 仍一次提交完整文件。接通 HTTP 分片后，Chrome 在第二片确认前关闭页面。重开同一 IndexedDB 后保留原文件和会话的身份，只补第 2、3 片。服务端已确认完成、浏览器未收回执的用例再按文件状态核对，三片均保留。
- 95 项 Chrome WASM 库测试、3 项构建后浏览器合同、`mp-server` 默认 feature 库编译检查与 OpenSpec 严格校验通过。高层资源上传、预签名刷新和真实文件后端运行验收继续跟踪。 [回归记录](../bugfix/BugFix-20261128-web-multipart-resume.md)

## 2026-11-28 · F6 6.2 浏览器资源上传续传

- RED 在 Chrome 发现缓存资源发送整文件请求，小封面请求缺少服务端所需的文件 ID 和桶。GREEN 让高层资源共用 HTTP 续传，原始缓存源与任务一起提交。浏览器重开后还原源文件，主资源与封面按用途恢复。
- 7 项编译后 Chrome 合同、95 项 WASM 库测试和 OpenSpec 严格校验通过。视频续传期间保持原小封面文件 ID，提取封面用例在新页面关闭重新提取能力。预签名刷新和真实后端队列验收继续跟踪。 [回归记录](../bugfix/BugFix-20261128-web-resource-multipart-resume.md)

## 2026-11-28 · F6 6.2 浏览器预签名分片

- RED 在 Chrome 观察到 `direct_s3` 配置仍访问代理初始化。GREEN 后按存储模式选择分片接口。页面重开只刷新尚未确认的第 2、3 片，远端 403 与本地到期各自只刷新相应的一片，保留原文件和会话。
- Chrome 记录请求中的认证头、Cookie 与 Referrer，并核对 IndexedDB 只留会话和 ETag。8 项编译后 Chrome 合同、95 项 WASM 库测试及 OpenSpec 严格校验通过。真实认证文件后端联调继续跟踪。 [回归记录](../bugfix/BugFix-20261128-web-presigned-part-refresh.md)

## 2026-11-28 · F6 6.2 浏览器真实文件服务

- 独立 PostgreSQL 17 应用 57 项 core 迁移，由受限服务角色启动 `mp-server`。匿名文件配置返回 401，真实账号登录和认证配置均返回 200。Chrome 通过生成的 WASM 登录后上传到本地文件存储。
- 第二片已被真实服务写入，回执被测试代理短暂保留。Chrome 关闭并重新打开后，原会话只有一次初始化，服务端成功接收分片序列为 1、2、2、3。带令牌下载核对全部 6 字节。真实 S3 服务运行和原生 Wire2 文件队列验收继续跟踪。 [验证命令](../detailed-design/testing/strategy.md#浏览器认证文件队列)

## 2026-11-28 · F6 6.2 浏览器真实对象存储

- 采用真实 Chrome、`mp-server`、PG17 和独立 MinIO。工作盘上的 MinIO 首片返回 507，改用挂载的临时稀疏镜像后完成测试。浏览器页面与对象存储使用不同端口，跨源 PUT 和 ETag 可读。
- 第二片收到 MinIO 的 200 后暂留回执。关闭页面并等原 URL 到期，向 MinIO 验证该 URL 返回 403。重开页面只刷新第 2、3 片，保持原文件及上传会话。最后鉴权下载 10,485,762 字节，SHA-256 一致。本地文件存储模式亦复跑。原生 Wire2 文件队列门禁继续跟踪。 [验证命令](../detailed-design/testing/strategy.md#浏览器认证文件队列)

## 2026-11-28 · F6 6.2 原生真实 Wire2 文件队列

- RED 依次观察到网关公钥缺失、真实令牌的授权策略复核返回 `AUTH_SESSION_SERVICE_UNAVAILABLE`，以及文件连接未协商 v2 返回 `NORMAL_CONNECTION_REJECTS_FILE_RPC`。授权策略改为在租户事务中读取迁移表。无建表权限的 PostgreSQL 登录可看到自己的策略，其他租户作用域查不到该条策略。
- 同一设备绑定账号登录真实 `mp-server`，专用文件连接用 v2 的首个文件 RPC 选定角色。真实 PG17、Redis、网关及本地存储连续四次通过原生门禁，覆盖并发 RPC、下载字节、流量隔离及 HTTP 队列暂停、恢复、取消和临时文件清理。41 项传输队列及 4 项 FileManager 接口测试复跑通过。
- F6 6.2 完成。原生进程中断的独立合同使用 RPC 夹具和真实分片 HTTP，浏览器续传已覆盖真实本地存储与 MinIO。 [回归记录](../bugfix/BugFix-20261128-wire2-file-queue-backend.md)

## 2026-11-28 · F6 6.3 原生受信请求

- 原生 `AppSession::trusted_request` 在 I/O 前复核启动票据、`request` 能力和 HTTPS 域名及端口。可选 Bearer 复用应用 OAuth 提供者。客户端关闭自动重试和重定向，传输失败分别映射到 9001 和 9002，关闭容器或解绑会结束在途请求。
- RED 分别触发离线请求与域名校验的未实现桩。真实 TCP 用例确认连接拒绝返回 9001，同一端口恢复监听无自动补发，后续显式请求正常得到 201。绑定用例通过签名启动和设备会话再发出 TLS 握手，核对 9001、错误端口 3416、未批准范围 3412 和零补发。Bearer 挑战用例覆盖非 Bearer 参数和引号内描述。
- 原生 SDK 默认套件 322 项通过，启用 IM 的库及绑定会话测试共 1,101 项通过。F6 6.3 继续跟踪 Web、宿主桥接和浏览器合同。 [Rust 宿主示例](../detailed-design/sdk/mp-sdk-core.md#rust-宿主受信请求)

## 2026-11-28 · F6 6.3 浏览器受信请求内核

- WASM 使用实际 Fetch，禁用环境 Cookie 和自动重定向。响应流超过 10 MiB 时立即结束读取。取消信号随请求 future 释放。Fetch 隐藏的重定向返回 3416，跨域需要开发者服务公开 Bearer 挑战头。
- Chrome 运行离线 RED 后，四项用例通过，覆盖连接失败码 9001、真实 HTTP 状态及内容、10 MiB 边界和 AbortSignal。原生库及会话测试共 213 项通过，包含四个依赖临时目录的存储布局用例。F6 6.3 继续跟踪小程序桥接和端到端验收。 [测试目标修复](../bugfix/BugFix-20261128-sdk-wasm-storage-layout-tests.md)

## 2026-11-28 · F6 6.1 事件队列持久化

- 原生 SQLite 和浏览器 IndexedDB 使用每应用的 `evq::v1::{app_id}` 记录。同实例、同宿主和同设备可以重开恢复。入队事务统一执行 5,000 条及序列化 2 MiB 两个上限，最旧记录先出队，超大的单条请求保留原队列。UUIDv7 与事件一起持久化。
- RED 在入队和原生事务桩复现。GREEN 验证第 5,001 条淘汰、字节边界、稳定事件 ID、跨应用和宿主隔离、Chrome 独立句柄并发写入，以及 SDK 在设备登记前离线入队。前台调度、签名批量发送及 1005 退避继续跟踪。 [Rust 宿主示例](../detailed-design/sdk/mp-sdk-core.md#rust-宿主事件入队)
- 原生库及绑定会话共 217 项通过，Chrome 套件 5 项通过。之前一次并行运行的既有票据日志断言未捕获四条记录，随后串行和并行重跑均通过。

## 2026-11-28 · F6 6.1 签名批量发送

- `MpSdk::flush_events` 按 500 条和签名请求 1 MiB 上限取 FIFO 前缀。SQLite 与 IndexedDB 同时保留发送租约和 `Retry-After` 截止时间，兼容前一阶段的数组记录。收到完整回执后只确认本次事件 ID。
- RED 触发显式发送桩。隔离 HTTP 服务实际验签并返回 429/1005 与 17 秒 `Retry-After`。再次调用核对同一截止时间且没有请求到达。另一个用例确认不完整回执保留事件、并发手动刷新只拿到租约状态、发送期间新入队的事件留给下一批。SDK 测试用的是签名合同服务器，当前 `mp-server` 路由目录仍记录 `dist.events.batch` 未挂载。
- 默认原生套件 331 项通过，启用 IM 的库及会话合同 1,110 项通过，Chrome 套件 5 项通过。
- F6 6.1 继续跟踪前台定时、达到 100 条和切后台时的自动触发。 [Rust 宿主入口](../detailed-design/sdk/mp-sdk-core.md#rust-宿主事件入队)

## 2026-11-28 · F6 6.1 前台事件调度验收

- `EventReporter` 接收宿主前台状态，以 30 秒、100 条和切后台为刷新触发。发送沿用持久租约并读取 1005 退避。后台新增事件继续入队，宿主结束时保留尚待发送的事件。
- RED 触发调度桩。GREEN 用可推进时钟核对 29 秒无请求、第 30 秒发起签名 HTTP。另有真实 HTTP 用例核对 99/100 条阈值、切后台刷新、后台保持队列，以及 1 秒 `Retry-After` 到期后以同一组 `event_id` 重试并收到回执。
- 默认原生套件 334 项、Chrome 套件 5 项通过，WASM 的 `im,request,updates` 组合编译通过。
- F6 6.1 的 SDK 验收完成。签名 HTTP 合同使用隔离服务，生产端点挂载及小程序桥接由各自任务跟踪。 [Rust 宿主入口](../detailed-design/sdk/mp-sdk-core.md#rust-宿主事件入队)

## 2026-11-28 · SA-07 分发事件正式路由

- `POST /v1/dist/events` 接入现有 Host Signature 与每 Host Key 120 RPM 配额。受限 PG17 事务提交批次和分析事件，收件设备号保存为租户 HMAC。
- 真实 API 的 RED 为 404，接通路由后复现首批密钥初始化 503。GREEN 核对原生 SDK 回执出队、批次与正文上限、租户隔离、重传去重和事务回滚。运行时路由目录已有 `dist.events.batch`。 [验收记录](../bugfix/BugFix-20261128-dist-events-ingestion.md)
- F7 11.2 的服务端事件核对已在本地 PG17 完成，staging 及四端宿主 E2E 仍待执行。

## 2026-11-28 · F6 9.7 ScyllaDB 初始化前置验证

- 本地 Compose 挂载当前的版本化 CQL。RED 为旧目录不存在，以及缺少迁移仍返回 0。GREEN 核对挂载、空目录拒绝、版本顺序和 CQL 失败传递。
- 三项新增脚本测试通过。全套 103 项中有两项失败，已在变更前的同一提交复现。Docker Engine socket 超时，平台设备令牌双库验收仍待真库运行。 [修复记录](../bugfix/BugFix-20261128-scylla-compose-migrations.md)

## 2026-11-28 · F6 4.8 控制台 WASM 凭据刷新

- `ManagementPipeline` 接受对应管理面的 Bearer 和刷新令牌。并发请求共享同一会话的刷新，旧令牌拒绝后重放至多一次，正文与请求 ID 沿用初始请求。清空或替换会话后，旧回执失效。
- RED 在 Chrome 触发凭据提供者未实现。GREEN 的 3 项 Chrome Fetch 合同覆盖 20 次写请求并发、刷新自身 1101、换账号时旧回执晚到。原管线 5 项测试在 WASM 执行。开发、租户、运营及汇总组合编译通过。
- F6 4.8 完成。控制台 WASM 绑定与发布、通用错误和重试仍由各自任务跟踪。 [接口示例](../detailed-design/sdk/console-sdk.md)

## 2026-11-29 · F6 3.5 原生文件配置异步读取

- 原生 `HttpClient` 接入 Reqwest，`FileClient::get_fs_config` 改为可取消的 async，`FileManager` 直接等待配置刷新。先前取消后的回环连接读超时，修复后收到 EOF。
- 原生默认库 195 项及回环合同 3 项通过。回环覆盖取消、错误和快照保留，以及认证请求不跟随重定向。原生 `im,p2p` 与 WASM 文件 feature 编译通过。 [回归记录](../bugfix/BugFix-20261129-file-config-request-cancellation.md)
- F6 3.5 继续跟踪文件传输的同步调用与移除 `ureq` 依赖。

## 2026-11-29 · F6 3.5 原生文件详情与分片续传

- 原生文件详情和 Range 使用异步 HTTP。每段核对 206、`Content-Range`、实际字节数和已知总长度。取消释放连接，已登记分片继续复用，重试会修剪未登记的尾部。并发下载同一文件时，同一 `FileManager` 的克隆共享缓存。
- RED 复现连接超时、未登记尾部跳段、错误密钥后返回密文和并发重复请求。GREEN 七项回环合同通过。默认 SDK 通过 341 项，51 项既有集成测试维持忽略。原生 `im,p2p` 和 WASM 文件组合通过编译。 [回归记录](../bugfix/BugFix-20261129-async-file-range-resume.md)
- F6 3.5 继续跟踪原生整文件读取、上传及 `ureq` 依赖移除。

## 2026-11-29 · F6 3.5 原生异步 HTTP 验收

- 原生整文件下载、表单和预签名上传、分片会话及删除均接入异步 HTTP。进度包装的活动记录随请求生命周期清理，代理分片可沿同一会话从已确认的 ETag 续传。
- RED 为整文件取消后连接读超时和进度包装遗留 1 条活动记录。GREEN 通过 11 项回环合同。默认原生测试通过 345 项，51 项维持忽略。`im,p2p` 库和集成套件通过 1,460 项，68 项维持忽略。原生 FFI 和 WASM 文件组合编译通过。 [回归记录](../bugfix/BugFix-20261129-async-file-http-migration.md)
- F6 3.5 完成。SDK 默认和 `im,p2p` 依赖树均无 `ureq`。文件和 SQLite 本地阻塞调用由 F6 3.6 跟踪。

## 2026-11-29 · F6 3.6 通用 SQLite 与文件任务索引

- `RusqliteSdkStorage` 在阻塞线程打开和迁移数据库，异步等待连接访问权后执行 SQL。传输任务、分片会话、资源任务和文件发送记录分别串行提交索引更新。
- 单线程真实写锁的 RED 复现了写入阻塞。四个并发写入的 RED 在重开数据库后各只恢复一条记录。GREEN 验证锁等待让出及四类记录全部恢复。默认 SDK 350 项通过，含传输队列 43 项，51 项既有忽略。`im,p2p` 套件 1,465 项通过，含 SQLite 11 项，68 项既有忽略。WASM 文件组合编译通过。 [回归记录](../bugfix/BugFix-20261129-sqlite-async-transfer-index.md)
- F6 3.6 继续跟踪本地文件 IO、IM 专用 SQLite 调用与浏览器分块让出。

## 2026-11-29 · F6 3.6 原生 `file_manager` 缓存 I/O

- `file_manager::FileManager` 的原生缓存读写和 Redb 元数据操作在阻塞线程执行。下载部分写入与检查点共用文件锁，完整明文写入后登记，上传最终路径在登记后清理原文件。清理失败时保留元数据，初始化支持全新目录。
- 管道用例复现读取阻塞单线程，精确基线复现移除失败仍返回 `Ok(())`。13 项回环合同通过，覆盖两个回归及已有取消、续传和同文件并发。默认套件串行通过 352 项，`im,p2p` 通过 1,467 项，分别有 51 项和 68 项既有忽略。WASM 文件组合编译通过。 [回归记录](../bugfix/BugFix-20261129-native-file-cache-workers.md)
- F6 3.6 继续跟踪高层 `file::FileManager` 本地缓存、IM 专用 SQLite 和 WASM 分块让出。

## 2026-11-29 · F6 3.6 高层文件缓存索引

- `file::FileManager` 的 SQLite 与 redb 缓存索引及磁盘维护使用阻塞线程。克隆共享缓存操作锁，普通缓存写入与索引更新顺序提交。临时明文在写入后登记，释放失败保留句柄。
- 使用 SQLite 独占锁复现缓存报告阻塞单线程。修复后，同一执行器可先释放写锁再读到 1 条记录、9 字节。默认 SDK 串行通过 353 项，`im,p2p` 通过 1,468 项，分别有 51 项和 68 项既有忽略。WASM 文件组合编译通过，FFmpeg 可选路径通过类型检查。 [回归记录](../bugfix/BugFix-20261129-file-cache-index-workers.md)
- F6 3.6 继续跟踪下载到路径、原生媒体编解码、IM 专用 SQLite 和 WASM 分块让出。

## 2026-11-29 · F6 3.6 原生路径下载续传

- 回环复现 2,097,158 字节只写入首个 1 MiB、暂停时 `.part` 目标提前出现。下载现在校验回复范围和总长，写入、JSON 检查点、发布与取消清理使用阻塞线程。旧记录按连续分片迁移。
- 队列接口 9 项通过，包括多分片、旧检查点、错误范围、无范围头时的 416 终止、暂停重传。默认 SDK 串行通过 358 项，`im,p2p` 通过 1,473 项，分别有 51、68 项既有忽略。WASM 文件组合编译通过。 [回归记录](../bugfix/BugFix-20261129-native-path-download-resume.md)
- F6 3.6 继续跟踪原生媒体编解码 I/O、IM 专用 SQLite 和 WASM 分块让出。

## 2026-11-29 · F6 3.6 IM SQLite 独立操作

- 原生 SDK 初始化、IM SQLite 查询和独立写入使用阻塞线程。真实 SQLite 写锁复现旧实现阻塞单线程，修复后执行器可先释放写锁，再读回完整的 64 位 Wire2 设备游标。IM SQLite 单测 14 项通过，1 项既有忽略。 [回归记录](../bugfix/BugFix-20261129-im-sqlite-workers.md)
- 默认 SDK 串行通过 358 项，`im,p2p` 通过 1,474 项，分别有 51、68 项既有忽略。58 项 Wire2 同步合同和 WASM `im,file` 编译通过。
- F6 3.6 继续跟踪原生 IM 批量事务、媒体编解码 I/O 和 WASM 分块让出。

## 2026-11-29 · F6 3.6 Wire2 历史与快照事务

- 原生 SQLite 的自有批次使用阻塞线程执行完整事务。历史页和会话快照提交后返回结果，快照发布前复核会话。回归用真实写锁验证等待时能调度其他任务，取消后无游标和确认记录。 [回归记录](../bugfix/BugFix-20261129-im-sqlite-batch-workers.md)
- 原生 `im,p2p` 套件 1,476 项通过，68 项既有忽略。WASM `im,file,sqlite` 编译及 Node WASM SQLite 账户同步 10 项通过。
- F6 3.6 继续跟踪差分、推送、游标恢复、媒体 I/O 和 WASM 分块。迁移账户更新时需处理取消发生在磁盘提交和内存游标更新之间的情况。

## 2026-11-29 · F6 3.6 账户差分和实时推送事务

- 账户差分及实时推送的原子批次使用 SQLite 阻塞线程。在成功提交后持有账户锁发布内存游标，然后返回批次结果。真实写锁回归验证提交后取消调用方，下一次推送可以写入后续消息，差分从已提交 PTS 开始。 [回归记录](../bugfix/BugFix-20261129-im-account-commit-workers.md)
- 原生 `im,p2p` 通过 1,478 项，68 项既有忽略。58 项 Wire2 同步合同和 Node WASM SQLite 账户同步 10 项通过。10,000 条差分性能测试单独通过，用例共用时 2.23 秒。
- F6 3.6 继续跟踪收件箱页游标写入、位点回退、缓存重建、媒体 I/O 和 WASM 分块。

## 2026-11-29 · F6 3.6 Wire2 收件箱与缓存恢复事务

- 原生 SQLite 收件箱页、缓冲尾部、QTS 回退、缓存失效和基线写入在阻塞线程提交。已应用 QTS、确认基线和对应连接的恢复状态按提交顺序发布。真实写锁回归验证取消等待后可以恢复已提交的 QTS 和缓存代数。 [回归记录](../bugfix/BugFix-20261129-wire2-recovery-workers.md)
- 原生 `im,p2p` 通过 1,480 项，68 项既有忽略。58 项 Wire2 同步合同和 Node WASM SQLite 账户同步 10 项通过。
- F6 3.6 继续跟踪原生媒体 I/O 和 WASM 分块让出。Rust 自定义存储集成可使用自有批次接口，原借用接口仍可调用。

## 2026-11-29 · F6 3.6 原生图片编解码

- PNG/JPEG 缓存裁剪和压缩在阻塞线程读取、处理并准备派生记录，通过已有缓存操作一次写入文件与索引。Unix 管道回归验证读取等待时执行器可调度其他任务，并核对派生结果为 2×3 PNG。 [回归记录](../bugfix/BugFix-20261129-native-image-workers.md)
- 默认 SDK 359 项通过，含文件传输队列 43 项。原生 `im,p2p` 1,481 项通过，WASM `im,file` 编译通过。
- F6 3.6 继续跟踪原生视频解码、转码及 WASM 分块让出。

## 2026-11-29 · F6 3.6 原生 WebM 缓存派生

- WebM 首帧、PNG 序列与 RGBA 序列在原生缓存工作线程完成读取、解码、派生写入和索引登记。真实管道验证两种缓存清单可在单线程执行器上等待外部写入，期间仍可调度其他任务。 [回归记录](../bugfix/BugFix-20261129-native-webm-cache-workers.md)
- 本地 LGPL FFmpeg 5.1.10 与 libvpx 1.15.2 真机动态链接。现有测试现场编码 VP9 后成功派生三种缓存产物。默认 SDK 360 项、`im,p2p` 1,482 项通过。WASM `im,file` 编译通过。
- F6 3.6 继续跟踪视频探测、缩略图、编辑与合成等媒体任务、WASM 分块让出。

## 2026-11-29 · F6 3.6 原生视频探测与缩略图

- FFmpeg 视频探测和缩略图使用阻塞线程处理源，缩略图完成编码后才写入文件并登记缓存。真实 VP9 管道验证调度让出、PNG/JPEG、读取时取消后保留原目标及终态。 [回归记录](../bugfix/BugFix-20261129-native-video-preview-workers.md)
- 默认 SDK 360 项、`im,p2p` 1,482 项通过。FFmpeg 的真实 VP9 预览与 WebM 派生测试通过，FFmpeg 单测 9 项通过，WASM `im,file` 编译通过。
- F6 3.6 继续跟踪视频编辑、上传预处理、合成及 WASM 分块让出。

## 2026-11-29 · F6 3.6 原生视频编辑

- 原生编辑入口使用阻塞线程运行 FFmpeg。编辑成功后流式计算摘要，在缓存访问锁内发布文件和索引。真实 VP9 管道回归覆盖 WebM 重封装、VP9 重新编码、MP4 导出与裁剪、编码进度回传及取消时保留原目标。 [回归记录](../bugfix/BugFix-20261129-native-video-editor-workers.md)
- 默认 SDK 360 项、`im,p2p` 1,482 项通过。动态 FFmpeg 的编辑、预览及 WebM 派生均通过，WASM `im,file` 编译通过。
- F6 3.6 继续跟踪原生上传预处理、合成及 WASM 分块让出。

## 2026-11-29 · F6 3.6 原生视频上传预处理

- 原生上传封面的读取、解码、编码和登记使用缓存工作线程。真实 VP9 管道与协议替身覆盖原始和重封装视频、PNG/JPEG 封面、等待让出、缓存复用以及封面上传后再发送视频。 [回归记录](../bugfix/BugFix-20261129-native-video-upload-workers.md)
- 默认 SDK 360 项、`im,p2p` 1,482 项通过。动态 FFmpeg 媒体回归 3 项通过，WASM `im,file` 编译通过。
- F6 3.6 继续跟踪原生媒体合成与 WASM 分块让出。

## 2026-11-29 · F6 3.6 原生媒体合成

- 音轨替换、混音和图层叠加的 FFmpeg 调用、帧读写与输出摘要在阻塞线程执行。每个任务使用独立中间目录，编码结束后登记缓存并发布最终路径。
- 采用真实 VP9、PNG 和 PCM 样本验收 H.264/AAC 导出、双音轨混音、单层与多层叠加。受控管道和 SQLite 触发器验证执行器可调度，取消或索引写入失败时保留原目标。
- F6 3.6 剩余 WASM 分块让出及浏览器运行时验收。 [回归记录](../bugfix/BugFix-20261129-native-media-composition-workers.md)

## 2026-11-29 · F6 3.6 浏览器传输摘要与中断

- 浏览器协议上传 MD5 和 IndexedDB 缓存校验按 1 MiB 分批，浏览器可在批次间运行待处理回调。HTTP 和 RPC 的中断使用每次尝试的子令牌，暂停和取消均可唤醒。
- Chrome 15 项通过，复现并覆盖计时回调饥饿、缺 Tokio runtime、两种缓存重开及订阅隔离。
- F6 3.6 继续跟踪 WASM SQLite 大 payload 分块。 [回归记录](../bugfix/BugFix-20261129-browser-file-transfer-cooperation.md)

## 2026-11-29 · F6 3.6 WASM SQLite 文件缓存

- SDK 文件管理器及下载队列分块读写 SQLite 载荷，每 1 MiB 让出一次。完整版本写入后经事务发布。旧 BLOB 由 SQLite 增量读取。
- Chrome 复核读写让出、旧缓存、取消保留原文件、跨连接并发替换和文件列表完整。
- F6 3.6 继续跟踪原生兼容层 SQLite 异步访问及最终验收。 [回归记录](../bugfix/BugFix-20261129-browser-sqlite-file-cache-chunks.md)

## 2026-11-29 · F6 3.6 原生兼容 SQLite 与协议会话库

- 兼容消息、键值及协议 SQLite 的异步路径使用阻塞工作线程。SDK 初始化也移出目录准备和数据库打开。同步构造器、数据库格式和非 Tokio 调用继续兼容。
- 真实 SQLite 写锁验收覆盖兼容库和协议库。F6 3.6 的直接借用批次 `try_commit_batch` 路径仍待迁移。它要保留调用方对批次的借用，SDK 正常账户流水已使用自有批次。 [回归记录](../bugfix/BugFix-20261129-native-legacy-sqlite-workers.md)

## 2026-11-29 · F6 3.6 借用 SQLite 批次及最终验收

- SQLite 事务在阻塞线程处理借用批次的 SQL，回调保留对调用方数据的借用。真实写锁、未提交数据对另一连接不可见、取消回滚和再次提交均通过。
- 默认 SDK 360 项、原生 IM/P2P 与 SQLite 1,487 项、Chrome WASM 18 项通过。指定的文件队列和 SQLite 存储测试共 56 项通过。
- F6 3.6 完成，整体 20/73。下一阶段跟踪 3.7 的有界关闭和上传任务恢复。 [回归记录](../bugfix/BugFix-20261129-borrowed-sqlite-batch-worker.md)

## 2026-11-29 · F6 3.7 上传任务数据持久化

- 从任务队列入队的原始上传数据按 1 MiB 写入持久任务存储，分块完整后才登记可调度快照。相同任务 ID 可在重开后继续使用。
- 通过真实 SQLite 验证完整字节恢复、尾块拒绝后回收以及完成后清理。
- F6 3.7 继续跟踪 5 秒有界关闭及端到端分片恢复。 [回归记录](../bugfix/BugFix-20261129-durable-upload-queue-payloads.md)

## 2026-11-29 · F6 3.7 SDK 上传队列有界关闭

- `SdkClient::shutdown` 停止调度并保存暂停快照。5 秒截止时间覆盖检查点写入与文件后台任务。按指定期限返回合约验证了未响应暂停的执行器，原生绑定也会在返回错误时清理关闭状态。
- 真实 SQLite 和 HTTP PUT 验证关闭后保留磁盘缓存与原任务。重开时只上传第 2、3 片，并使用原会话和第 1 片 ETag 完成确认。
- F6 3.7 继续跟踪 `MpSdk` Foundation 实例关闭及注入的 runtime 验收。 [回归记录](../bugfix/BugFix-20261129-sdk-upload-shutdown.md)

## 2026-11-29 · F6 3.7 Foundation 实例关闭

- `MpSdk::shutdown` 关闭本实例的票据、应用绑定和签名请求。自建运行时在截止时间内关停，注入的宿主运行时继续可用。停止后释放存储根登记。
- 通过自建及注入运行时的隔离用例与真实签名 HTTP。共享运行时上关闭一个实例后，另一个可以继续设备登记。 [回归记录](../bugfix/BugFix-20261129-foundation-instance-shutdown.md)
- F6 3.7 完成，整体 21/73。指定关闭与续传验收通过。默认 SDK 365 项、原生 IM/P2P 与 SQLite 1,493 项、Chrome WASM 19 项通过。

## 2026-11-29 · F6 3.2 文件与 IM 异步后台任务

- 原生文件传输和资源任务共享队列的本地执行器，保留并发调度、关闭等待和分片续传。IM 接收循环和 QTS 确认随各自生命周期启动和释放。
- SDK 核心原有 29 处 `block_on` 已移除。新增并发上传、QTS 计时与释放回归。 [回归记录](../bugfix/BugFix-20261129-sdk-async-local-workers.md)
- F6 3.2 完成，整体 22/73。原生默认通过 366 项，原生 IM/P2P 与 SQLite 全量最终通过 1,497 项。Chrome WASM 通过 19 项，UniFFI 的 IM 构建通过。
- 接下来处理 F6 3.1 的实例运行时归属，并继续绑定层异步迁移。

## 2026-11-29 · F6 3.1 原生 IM 实例执行器

- 新增共享的 `RuntimeHolder`。Foundation 支持自建及注入运行时。原生 Wire2 `ImClient` 使用独立运行时处理连接、SQLite outbox 和 Dart 回调。
- Foundation 4 项、原生 IM 绑定 149 项及 IM/P2P 绑定 158 项通过。验证释放一个 IM 实例后，另一个继续执行，以及 Dart 平台构造的失败回调由所属实例交付。 [回归记录](../bugfix/BugFix-20261129-native-im-runtime-isolation.md)
- F6 3.1 继续跟踪旧版绑定中剩余的全局运行时调用，完成进度仍为 22/73。

## 2026-11-29 · F6 3.1 旧版 SDK、认证和文件实例执行器

- 旧版 `SdkClient`、认证和文件子对象共享所属实例的执行器。关闭并释放其中一个 SDK 及其子对象后，该执行器上的挂起任务取消，另一个 SDK 继续可用。 [回归记录](../bugfix/BugFix-20261129-legacy-sdk-runtime-ownership.md)
- 原生 IM/P2P 绑定全量通过 159 项，覆盖认证、文件和 SQLite 目录隔离。
- F6 3.1 剩余消息、P2P、兼容自由函数及旧运行时模块。绑定方法的异步导出继续由 3.3、3.4 跟踪。

## 2026-11-29 · F6 3.1 绑定全局运行时移除

- 消息对象继承认证执行器，独立 P2P 聊天和发现持有自己的执行器。同步消息兼容函数使用本地请求会话，可在宿主 Tokio 任务调用。
- 绑定源码扫描已无全局 `RUNTIME`。原生 IM/P2P 绑定通过 151 项，Foundation 通过 4 项。 [回归记录](../bugfix/BugFix-20261129-message-p2p-runtime-ownership.md)
- F6 3.1 完成，整体 23/73。下一阶段为 F6 3.3 的 UniFFI 异步导出。

## 2026-11-29 · F6 3.3 UniFFI 异步认证

- Swift 和 Kotlin 提供 `AuthManager.create` 以及可等待的登录、刷新、登出和状态查询。同步构造用于配置本地句柄。认证操作在所属实例上执行，外部取消会停止未完成任务。
- 认证源码中无 `block_on`。原生 IM/P2P 绑定全量通过 153 项，核心认证通过 10 项。Swift 静态库实测通过，启用 P2P 后 iOS 示例类型检查及 Android 测试源码编译通过。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-auth.md)
- F6 3.3 继续跟踪文件、SDK 辅助方法与平台入口。总体进度 23/73。

## 2026-11-29 · F6 3.3 UniFFI 本地文件和分片控制

- `FileClient` 的元数据、分片登记、操作状态及暂停恢复改为异步。暂停标记跟随分片会话，更新结束后在锁外通知进度。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-state.md)
- 原生绑定 155 项和核心文件队列 45 项通过。Swift 静态库实测和 Android Kotlin 编译通过。
- F6 3.3 继续跟踪文件网络请求、`FileManager`、SDK 辅助方法与平台入口。总体进度 23/73。

## 2026-11-29 · F6 3.3 UniFFI 普通上传和下载

- 普通及元数据上传、整文件和 Range 下载转为异步。实例按需启动线程绑定的文件执行器，保留协议 future 的线程本地状态。
- 原生绑定通过 156 项，覆盖回环登录、上传、整文件下载、Range 下载及输入校验。Swift 生成绑定类型检查及 Android Kotlin 绑定编译通过。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-rpc.md)
- F6 3.3 继续跟踪分片提交、完整性校验、`FileManager`、SDK 辅助方法与平台入口。总体进度 23/73。

## 2026-11-29 · F6 3.3 分片提交和完整性校验

- `FileClient` 完成分片提交、SHA-256 与完整性校验的异步导出。阻塞线程负责字节拼接及摘要，回归覆盖分片顺序、会话释放和摘要错误。
- 原生 IM/P2P 绑定全量通过 157 项，Swift 类型检查及 Android Kotlin 编译通过。F6 3.3 剩余 `FileManager`、SDK 辅助方法与平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-completion.md)

## 2026-11-29 · F6 3.3 异步传输队列

- `FileManager` 的普通上传和下载入队、任务控制、全队列暂停和恢复及查询改为异步。接受的命令完成持久写入，外部 future 可独立停止等待。
- 原生 IM/P2P 绑定通过 159 项，Swift 类型检查及 Android Kotlin 编译通过。F6 3.3 剩余文件资源、媒体、缓存、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-transfer-queue.md)

## 2026-11-29 · F6 3.3 异步文件资源任务

- 文件及媒体资源任务的入队、查询、暂停恢复、移除，以及临时文件句柄释放改为异步。Swift 和 Kotlin facade 已接入异步释放。
- 原生绑定全量通过 160 项，iOS Simulator Swift 类型检查及 Android Kotlin 编译通过。F6 3.3 继续跟踪立即执行的文件和媒体操作、缓存、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-resources.md)

## 2026-11-29 · F6 3.3 文件发送记录和传输设置

- 本地文件发送记录的新增、更新、筛选及删除，以及传输并发设置和可续传状态改为异步。
- 原生 IM/P2P 绑定通过 161 项，Swift 类型检查及 Android Kotlin 编译通过。F6 3.3 继续跟踪即时文件与媒体操作、缓存、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-send-records.md)

## 2026-11-29 · F6 3.3 本地路径和缓存上传

- 路径导入并上传及缓存文件上传改为异步。真实临时文件和记录型 RPC 验证返回的服务端及本地缓存 ID。原生绑定全量通过 162 项，Swift 类型检查及 Android Kotlin 编译通过。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-path-uploads.md)
- F6 3.3 继续跟踪即时准备、下载、媒体、缓存、SDK 辅助方法及平台入口。总体进度 23/73。

## 2026-11-29 · F6 3.3 本地缓存准备

- 字节和路径导入改为可等待方法。Swift 和 Kotlin 资源 facade 等待本地缓存句柄，iOS 和 Android 示例使用对应异步入口。
- 原生 IM/P2P 绑定全量通过 163 项，启用 P2P 的 iOS Simulator 和 Android 示例编译检查通过。F6 3.3 继续跟踪即时上传下载、媒体、缓存管理、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-local-file-prepare.md)

## 2026-11-29 · F6 3.3 字节上传和可用文件

- 字节导入并上传、可用文件句柄获取已改为异步，Swift 和 Kotlin facade 及示例同步更新。回归检查服务端文件 ID、缓存内容和句柄释放。
- 原生 IM/P2P 绑定全量通过 164 项，启用 P2P 的 iOS Simulator 和 Android 示例编译检查通过。F6 3.3 继续跟踪媒体、兼容上传下载、缓存管理、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-usable-file.md)

## 2026-11-29 · F6 3.3 媒体和视频资源

- 媒体查询及两条视频封面上传入口改为异步，移动资源 facade 和示例随之更新。验收覆盖实际媒体缓存读取、句柄释放及视频参数校验。
- 原生绑定全套通过 165 项，启用 P2P 的 iOS Simulator 和 Android 示例编译检查通过。F6 3.3 继续跟踪兼容上传下载、媒体任务、缓存管理、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-media-access.md)

## 2026-11-29 · F6 3.3 高层兼容下载

- 普通下载、落盘、重试、分片续传和批量下载使用异步入口。宿主 Tokio 回归验证缓存、进度、分片日志清理、批量顺序、失败计数与错误详情。
- 原生 IM/P2P 绑定通过 166 项。iOS Simulator Swift SDK 与示例类型检查通过，Android Kotlin SDK、示例与设备测试源编译通过。F6 3.3 继续跟踪兼容上传、媒体任务、缓存管理、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-compat-download.md)

## 2026-11-29 · F6 3.3 高层兼容上传

- 普通上传、带本地元数据的上传、批量上传及会话进度刷新使用异步入口。回归验证上传进度、批量顺序、操作计数和缺失会话的错误详情。
- 原生 IM/P2P 绑定通过 167 项。iOS Simulator Swift SDK 与示例类型检查通过，Android Kotlin SDK、示例与设备测试源编译通过。F6 3.3 继续跟踪媒体任务、缓存管理、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-compat-upload.md)

## 2026-11-29 · F6 3.3 文件缓存管理

- 文件缓存查询、补下载与派生图片、索引对账和清理使用异步入口。临时目录回归覆盖文件读取、命中、用量、清理策略与重新下载。Swift 示例在清理完成后刷新用量。
- 原生 IM/P2P 绑定通过 168 项。iOS Simulator Swift SDK 和示例通过类型检查，Android Kotlin SDK、示例和两组设备测试源通过编译。F6 3.3 继续跟踪媒体任务、文件管理器初始化、SDK 辅助方法及平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-cache.md)

## 2026-11-29 · F6 3.3 媒体任务

- 媒体和合成任务提交、终态查询、筛选与取消使用异步入口。受控进度回调验证宿主结束等待后仍可查询结果。并行 RPC 回归使用独立文件 ID，避免测试替身覆盖彼此缓存。
- 原生 IM/P2P 绑定通过 169 项。iOS Simulator Swift SDK 和示例通过类型检查，Android Kotlin SDK、示例和两组设备测试源通过编译。F6 3.3 继续跟踪媒体导入与解码、平台处理器注册、文件管理器初始化及 SDK 辅助方法。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-media-tasks.md)

## 2026-11-29 · F6 3.3 媒体导入与 WebM 解码

- 本地导入、探测、WebM 首帧和 PNG/RGBA 帧序列使用异步入口。播放器优先加载 RGBA，回退支持 PNG，并阻止已作废的加载替换画面。
- 原生 IM/P2P 绑定通过 170 项，额外的 FFmpeg 链接测试成功解码真实 VP9 样本。iOS Simulator Swift SDK 和示例通过类型检查，Android Kotlin SDK、示例和两组设备测试源通过编译。F6 3.3 继续跟踪平台处理器注册、文件管理器初始化及 SDK 辅助方法。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-media-decoding.md)

## 2026-11-29 · F6 3.3 文件管理器初始化

- Swift 与 Kotlin 可等待 `FileManager.create` 或 `SdkClient.getFileManager`。独立工厂与 SDK 派生句柄沿用认证实例运行时。异步宿主回归覆盖初始化和两实例关闭隔离。
- 原生 IM/P2P 绑定通过 170 项。iOS Simulator Swift SDK 与示例类型检查通过，Android Kotlin SDK、示例和两组设备测试源通过编译。F6 3.3 继续跟踪平台处理器注册与 SDK 辅助方法。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-file-create.md)

## 2026-11-29 · F6 3.3 平台媒体处理器注册

- 媒体和合成处理器在异步宿主注册或清除后立即生效。Swift 和 Kotlin 资源 facade 等待注册完成，`file.rs` 与 `auth.rs` 同步等待零命中。
- 原生 IM/P2P 绑定通过 170 项，iOS Simulator Swift SDK 与示例完成类型检查，Android Kotlin SDK、示例和两组设备测试源完成编译。F6 3.3 继续跟踪 SDK 辅助方法及平台入口审查。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-media-registration.md)

## 2026-11-29 · F6 3.3 SDK 生命周期

- SDK 初始化、关闭、重启、配置和前后台切换使用实例异步执行器，硬暂停与恢复依次运行。回归验证宿主放弃等待后已接收的初始化仍然完成，以及并发重启和关闭后的状态。备份恢复与清理沿用同一生命周期顺序。
- 原生 IM/P2P 绑定 171 项通过。默认 Swift 和 Android 绑定编译通过，默认静态 Rust 库完成真实 macOS Swift 生命周期冒烟。启用 P2P 的 iOS Simulator SDK 与示例、Android SDK 与设备测试源通过编译检查。Flutter 三端用生成的真实 SDK 绑定及 Flutter 接口替身编译，设备运行尚待验收。F6 3.3 继续跟踪 SDK 数据、协议和平台辅助方法。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-sdk-lifecycle.md)

## 2026-11-29 · F6 3.3 SDK 数据管理

- 配置、统计、功能开关、事件订阅、缓存清理和备份使用异步入口。用临时文件验证导出与恢复，检查缓存统计和清理只处理 SDK 文件。
- 原生 IM/P2P 绑定通过 171 项。iOS Simulator Swift SDK 与示例类型检查通过，Android Kotlin SDK、示例与两组设备测试源通过编译。F6 3.3 继续跟踪 SDK 请求队列、协议同步、KV 和平台入口。总体进度 23/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-sdk-data.md)

## 2026-11-29 · F6 3.3 请求与 KV

- 原生请求队列、KV、更新同步、监听及诊断迁移完成。SQLite 验证持久化、重开、应用隔离和 TTL。重试使用线程绑定执行器推进已接收的协议任务。四个指定模块的同步等待零命中。
- 原生 IM/P2P 绑定 172 项通过，其中认证与文件属性测试模块共 9 项。Swift 默认绑定、iOS Simulator SDK 与示例、Android 默认绑定及启用 P2P 的 SDK、示例和设备测试源均通过编译。F6 3.3 完成，总体进度 24/73。下一阶段跟踪消息、P2P 和其余 C ABI 等待。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-sdk-requests.md)

## 2026-11-29 · F6 3.4 原生 Wire2 IM

- `ImClient` 创建、平台凭据交换、推送登记与退出可由宿主等待，协议任务在实例执行器推进。默认 Swift 和 Kotlin 补齐显式加密模式。
- 原生 IM/P2P 绑定通过 174 项。iOS Simulator SDK 和示例、Android SDK、示例和设备测试源通过编译。macOS Swift 连接实际静态库，实测非法应用、非法来源和结构化 9012。F6 3.4 继续跟踪旧版消息、P2P 和 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-im-host.md)

## 2026-11-29 · F6 3.4 P2P LAN 发现

- 发现启停、设备列表及事件提取使用异步入口。Swift 与 Kotlin 示例串行执行界面操作，关闭时回收发现句柄。测试从外部 Tokio 执行器验证并发提取只交付一次，以及停止幂等。
- 原生 IM/P2P 绑定通过 174 项。iOS Simulator SDK 与示例、Android SDK、示例及设备测试源通过编译。F6 3.4 继续跟踪 P2P 聊天、旧版消息和 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-p2p-discovery.md)

## 2026-11-29 · F6 3.4 P2P 聊天

- 聊天启停、设备登记、发送及读取改为异步。回归验证并发启停顺序、登记与发送回执、并发收件箱只提取一次。两端示例按序执行操作，Android 自动刷新随宿主协程释放。
- 原生 IM/P2P 绑定通过 174 项，原生 Iroh 配置通过 5 项聊天契约，包含实际回环收发。iOS Simulator SDK 与示例、Android SDK、示例及设备测试源通过编译。F6 3.4 继续跟踪旧版消息和 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-p2p-chat.md)

## 2026-11-29 · F6 3.4 旧版消息连接

- 连接、重连、断开、状态和消息与连接监听登记改为异步。回归验证状态锁让出、三个连接入口拒绝未认证会话、监听可等待和断开后的查询。
- 原生 IM/P2P 绑定通过 175 项。iOS Simulator SDK 与示例、Android SDK、示例及设备测试源通过编译。macOS Swift 使用实际静态库验证连接拒绝和断开状态。F6 3.4 继续跟踪旧版消息创建与协议操作及 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-connection.md)

## 2026-11-29 · F6 3.4 旧版消息创建

- 默认和自定义存储工厂异步创建消息句柄。阻塞线程创建目录，测试在宿主任务中验证目录和文件路径错误。Swift 实际静态链接验证默认创建、SQLite 目录及配置错误类型。
- 原生 IM/P2P 绑定通过 175 项。iOS Simulator SDK、示例和测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。恢复验收工具已迁移异步工厂和轮询，真实后端运行单独验收。F6 3.4 继续跟踪旧版协议与 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-create.md)

## 2026-11-29 · F6 3.4 旧版消息更新查询

- 更新存储、诊断快照、会话分页和查找、显式差量同步使用异步入口。宿主执行器回归覆盖未初始化、同一条会话的原生与 JSON 结果、分页、缺失项和错误详情。
- 原生 IM/P2P 绑定通过 176 项。iOS Simulator SDK、示例及测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。F6 3.4 继续跟踪协议配置、消息操作和 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-updates.md)

## 2026-11-29 · F6 3.4 旧版协议配置

- 协议配置和更新监听迁移为异步。存储、账号、SDK API 和原始 RPC 传输一起发布。回归验证配置拒绝后保留前一会话，以及重新配置和监听摘除并发时回收两份 API 的引用。
- 原生 IM/P2P 绑定通过 177 项。iOS Simulator SDK、示例及测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。macOS Swift 链接实际静态库验证协议配置和会话查询。F6 3.4 继续跟踪消息操作和 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-protocol.md)

## 2026-11-29 · F6 3.4 旧版消息发送与历史

- 消息发送、回复、文件消息、已读、删除、历史查询与本地编辑已异步。发送将本地消息与其元数据一起提交，导入和导出的文件读写使用阻塞线程。回归核对持久化发送请求和临时文件往返恢复回复。
- 原生 IM/P2P 绑定通过 178 项。iOS Simulator SDK、示例和测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。F6 3.4 继续跟踪本地会话和设置、其余兼容 RPC 及 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-message-flow.md)

## 2026-11-29 · F6 3.4 旧版消息本地状态

- 会话成员、输入状态、反应、在线状态、设置、统计及本地清理可以等待。回归验证并发更新、保留策略及两个共享认证的消息句柄各自持有设置。
- 原生 IM/P2P 绑定通过 179 项。iOS Simulator SDK、示例和测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。F6 3.4 继续跟踪兼容 RPC、属性用例及 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-local-state.md)

## 2026-11-29 · F6 3.4 旧版原始 RPC

- 频道举报、误判反馈、授权 TTL、连接初始化和 DH 配置使用异步协议请求。宿主回归验证畸形输入、缺少协议、有效参数和回环网络错误。消息客户端实现文件同步等待零命中。
- 原生 IM/P2P 绑定通过 179 项。iOS Simulator SDK、示例及测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。F6 3.4 继续跟踪 `messaging/preamble.rs` 的兼容接口、Dart C ABI 及两组属性用例。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-rpc.md)

## 2026-11-29 · F6 3.4 旧版消息兼容接口

- 115 个兼容导出完成异步迁移，消息模块同步等待零命中。非 Tokio 宿主验证原生调用的本地请求 ID，以及执行器间传递的错误详情。
- 原生 IM/P2P 绑定通过 179 项。iOS Simulator SDK、示例和测试源通过类型检查，Android SDK、示例、单测及设备测试源通过编译。F6 3.4 继续跟踪 Dart C ABI 和认证与文件属性用例。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-uniffi-async-legacy-compat.md)

## 2026-11-29 · F6 3.4 异步属性用例

- 认证和文件属性用例等待实际 SDK 操作，保留 100 个随机输入与反例缩减。非 Tokio 执行器验证认证状态读取。原生 IM/P2P 绑定通过 179 项。
- F6 3.4 的同步等待仅剩 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-async-ffi-properties.md)

## 2026-11-29 · F6 3.4 Dart Wire2 生命周期

- Dart 通过 `ImClient.create` 等待原始凭据建连，通过完成回调等待推送登记和退出。与平台凭据共用 C 回调协议。修正 Rust 集成夹具的异步调用。
- 原生 IM/P2P 绑定通过 179 项，Dart 分析及 2 项专项测试通过。真实 PostgreSQL 17、Dart 与 WS/WSS 验证平台续期、原始凭据建连、离线出站重放、推送令牌轮换及退出解绑。F6 3.4 继续跟踪其余 Dart C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-wire2.md)

## 2026-11-29 · F6 3.4 Dart 认证

- Dart 认证的 6 个原生操作改用实例执行器及完成回调。Dart 按顺序处理同一会话的登录、续期、读取与退出，释放前完成已受理的操作。认证及 Wire2 复用字符串完成回调的所有权规则。
- 原生 IM/P2P 绑定通过 179 项，Dart 认证、Wire2 和示例共 10 项通过。认证测试使用实际原生库和同一 isolate 的 HTTP 服务器，验证了登录、续期、退出、HTTP 409 详情和恢复令牌。F6 3.4 继续迁移 SDK 生命周期、文件和旧版消息 C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-auth.md)

## 2026-11-29 · F6 3.4 Dart SDK 生命周期

- SDK 初始化、前后台切换、生命周期状态与关闭通过完成回调。同步 `isReady` 即时读取当前原生实例。并发初始化、关闭、从软暂停升级为硬暂停及恢复均用真实 Dart 原生库验证。
- 179 项原生绑定通过。本机 Dart 原生库全量对照为 186 通过、19 跳过、21 失败，两项新增用例通过，21 项失败与 `c081c855` 一致。C ABI 还剩 92 处同步等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-sdk-lifecycle.md)

## 2026-11-29 · F6 3.4 Dart SDK 应用 KV 与待处理请求

- SDK 客户端、产品门面和 C ABI 的 6 个存储及请求接口改用完成回调。二进制读取由 Dart 复制并释放原生内存。关闭等待已排队的操作，SQLite 保持按应用隔离。
- 179 项 Rust 原生绑定用例和 22 项本机 Dart 专项通过，覆盖应用 KV、生命周期、认证、Wire2 与产品入口。C ABI 还剩 86 处同步等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-sdk-kv.md)

## 2026-11-29 · F6 3.4 Dart SDK 协议和诊断

- SDK 协议运行时配置、更新同步、E2EE 指标、文件诊断和可选 P2P 邮箱完成异步迁移。原生同步调用的错误详情通过完成回调传回，真实后端示例的配置和同步调用已更新。
- 179 项 Rust 原生绑定用例和 24 项本机 Dart 专项通过。回环 HTTP 验证 Dart 处理升级请求与接收网络错误，P2P 原生库验证暂停错误。C ABI 还剩 81 处同步等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-sdk-protocol.md)

## 2026-11-29 · F6 3.4 Dart SDK 更新监听

- 原生更新监听的替换和清理通过同一异步入口。旧 Dart 回调在解除注册后关闭。硬暂停、前台恢复与协议运行时更换均处理当前监听注册。
- 179 项 Rust 原生绑定、24 项 Dart 专项及改动后的两项协议用例通过。SDK 客户端 C ABI 已完成迁移，尚有 79 处等待集中在旧版消息和文件 C ABI。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-sdk-listener.md)

## 2026-11-29 · F6 3.4 Dart FileClient 直接传输

- 直接上传、下载及取消通过异步 C 回调。提交时复制上传数据，下载回调交付二进制结果，原生执行器保留在途资源。
- 原生 Rust 179 项和本机 Dart 25 项通过。回环服务器验证 SDK 登录、appId、二进制 multipart 传输、禁止下载的错误详情以及释放句柄后完成下载。C ABI 还剩 76 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-client.md)

## 2026-11-29 · F6 3.4 Dart FileManager 初始化

- Dart 文件管理器由原生回调交付句柄，首次调用等待 `ready`。文件客户端与管理器分别保留句柄，管理器将提交时的应用 ID 固定用于缓存与请求。
- 文件内核 116 项通过、4 项忽略，原生绑定 179 项及 Dart 27 项通过。C ABI 还剩 75 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-open.md)

## 2026-11-29 · F6 3.4 Dart FileManager 直接传输与入队

- 管理器的直接上传、下载和三种入队接口改用完成回调。真实 HTTP 请求确认上传、下载和文件元数据都使用管理器固定的应用范围，下载在释放 Dart 句柄后完成。
- 原生 Rust 179 项和 Dart 29 项通过。入队测试验证快照可读取及目标路径。C ABI 还剩 70 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-transfers.md)

## 2026-11-29 · F6 3.4 Dart 文件队列控制与缓存

- 队列控制、过滤、并发限制、缓存大小及清理通过异步完成回调。缓存清理持有管理器，Dart 可在清理返回后读到当前大小。
- 原生 Rust 179 项和本机 Dart 29 项通过，覆盖暂停、恢复、取消、重试、移除及真实下载缓存清理。C ABI 还剩 56 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-controls.md)

## 2026-11-29 · F6 3.4 Dart 文件缓存与租约

- 十三个文件缓存和资源操作改用完成回调，Dart 包导出缓存、变体和索引报告类型。真实回环验证本地文件准备及上传、命中、文件与媒体租约释放、索引修复和删除。
- 179 项 Rust 绑定和 29 项 Dart 专项通过。C ABI 还剩 43 处等待，其中 17 处在文件媒体、资源任务及发送记录，26 处在旧版消息。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-cache.md)

## 2026-11-29 · F6 3.4 Dart 文件发送记录

- 文件发送记录的写入、过滤查询、单项与批量删除通过完成回调，从 Dart 主包导出记录类型。
- 179 项 Rust 绑定和 30 项 Dart 专项通过。本机测试验证中文附言、可选字段、删除计数和幂等清理。C ABI 还剩 39 处等待，其中 13 处在文件媒体与资源任务，26 处在旧版消息。总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-records.md)

## 2026-11-29 · F6 3.4 Dart 文件媒体

- 组合上传、视频封面、WebM 解码、媒体任务及合成别名使用完成回调。文件管理器 C ABI 的同步等待已清除。
- Rust 179 项和 Dart 31 项通过，覆盖真实 HTTP 组合上传、媒体任务的类型化快照、失败状态与无效输入。Dart 专项的媒体解码覆盖错误路径。剩余 26 处等待在旧版消息，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-file-manager-media.md)

## 2026-11-29 · F6 3.4 Dart 旧版消息构造和监听

- 消息句柄、存储和指标诊断及原生监听注册通过异步回调。首次消息操作等待初始化，释放时先解除监听。
- Rust 179 项、原生 Dart 专项 33 项、无原生库 Dart 全量 165 项通过。C ABI 还剩 19 处旧版消息等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-legacy-messaging-open.md)

## 2026-11-29 · F6 3.4 Dart 旧版消息协议

- 旧版 Dart 协议配置、连接、断开及主动同步由实例回调完成。协议操作按 Dart 调用顺序执行，连接失败恢复断开状态。
- 179 项 Rust 和 34 项 Dart 原生专项通过。回环测试验证升级请求与 403 详情、失败配置回退及监听释放。C ABI 还剩 14 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-legacy-messaging-protocol.md)

## 2026-11-29 · F6 3.4 Dart 旧版 protobuf 与频道举报

- 三个 protobuf RPC 及两种频道举报走实例异步回调，保留二进制结果和错误详情。修正缺少设备型号字段的 Dart 协议测试。
- Rust 179 项和 Dart 消息专项 18 项通过，1 项跳过。真实回环确认五次 WebSocket 升级收到 403。C ABI 还剩 9 处等待，总体进度 24/73。 [回归记录](../bugfix/BugFix-20261129-dart-async-legacy-messaging-raw.md)

## 2026-11-29 · F6 3.4 原生绑定异步验收

- Dart 的发送、历史、会话、已读、删除和 Feed 已使用实例完成回调。SDK 核心与绑定源码的同步运行时等待清零。
- 179 项 Rust 绑定、5 项 Iroh P2P 属性、51 项 Dart 原生专项、2 项 PostgreSQL 17 上的 WS/WSS 平台 IM 验收通过。Dart 挂载原生库的全量测试 201 项通过、19 项跳过、20 项失败，失败项均在 `c081c855` 基线中。
- F6 3.4 完成，总体进度 25/73。F6 3.8 继续跟踪全 SDK 门禁中的属性测试执行器。 [回归记录](../bugfix/BugFix-20261129-dart-async-legacy-messaging-data.md)

## 2026-11-29 · F6 3.8 SDK 静态门禁

- 将剩余 29 处测试同步等待改为在异步宿主上运行属性用例，保留随机输入、失败缩减和退避虚拟时钟。全 SDK 静态检查零命中。
- 核心属性测试 24 项通过，WASM 绑定的原生属性测试 4 项通过，另有 1 项沿用外部服务条件。本地进程级回归确认违规的核心、绑定及测试源码让门禁返回 1，正常异步样本通过。远端 SDK 工作流为 `disabled_manually`，实际测试 PR 仍待远端验收。总体进度 25/73。 [回归记录](../bugfix/BugFix-20261129-sdk-static-async-properties.md)

## 2026-11-29 · F6 3.9 共享 C ABI 线程规则

- 按实际构建选择的 Port 策略验证 BD-04。debug 断言，release 返回不可重试的 `9030 sdk.binding_thread` 并附端口名，两种构建均未进入宿主回调。
- debug 和 release 各通过 51 项 C ABI 测试，既有工作线程上的成功回调继续通过。F6 3.9 完成，总体进度 26/73。 [线程策略测试](../../sdk/c-abi-core/src/ports.rs)

## 2026-11-29 · F6 4.3 宿主桥就绪与重新认证

- 实际签名 HTTP 返回 3414 后，原授权订阅收到 `reauth_required`，其他模块调用和订阅在重新绑定成功前返回 9011。绑定后恢复同一票据的调用和授权快照。
- 原生默认 32 项和 IM 33 项通过，包含就绪订阅及禁用 IM 的 9012。Chrome 的 WASM 宿主合同 2 项通过。F6 4.3 完成，总体进度 27/73。 [回归记录](../bugfix/BugFix-20261129-sdk-bridge-reauth-readiness.md)

## 2026-11-29 · F6 4.5 绑定应用 Store

- `AppSession::store()` 将当前票据和应用绑定映射为原生 SQLite 或浏览器 IndexedDB。相同逻辑键可用于不同应用与实例，解绑时可以保留或定向清除。禁止路径符号链接指向应用目录外。
- Chrome IndexedDB 合同通过。原生默认 238 项通过、2 项跳过，`im,im-group` 1,139 项通过、7 项跳过。原生合同覆盖能力拒绝、解绑后的句柄失效、过期和删除。使用当前就绪状态完善了上一阶段旧授权订阅单测的夹具。
- F6 4.5 继续跟踪凭据缓存与 IM 持久化组合验收。总体进度 27/73。 [回归记录](../bugfix/BugFix-20261129-sdk-bound-store.md)

## 2026-11-29 · F6 4.5 应用和实例隔离验收

- 三次相同 scope 的真实 HTTP PKCE 交换分别使用当前应用子客户端和当前实例设备凭据。验证各自复用、拒绝其他应用或实例的刷新回执、解绑只退役目标缓存、退出只清当前实例。
- 原生签名 HTTP 组合默认 34 项、IM 35 项全部通过。最新源码重新编译的两项 PG17/WSS 验收覆盖两宿主实例的持久化、互发、解绑及五条离线消息的连续差量。
- F6 4.5 完成，总体进度 28/73。安全存储及正式宿主端口继续按 F6 4.7 与 4.9 跟踪。 [凭据隔离合同](../../sdk/core/tests/platform_device_session.rs)

## 2026-11-29 · F6 10.2 原生设备证书登记

- 原生绑定应用经当前 Wire2 接入点登记 P2P 端点。每次登记通过 Auth 获取新证书，并由登记设备的 Ed25519 签名端口签署端点 ID。
- 2026-12-02 使用本机 Auth、隔离 PostgreSQL 17.12 和 Wire2 WSS 复跑登记、续签、端点发现及篡改拒绝，完成 F6 10.2。 [复验回执](../gates/evidence/f6-local-certified-p2p/receipt.json)
- PG17/WSS 验证真实登记、签名篡改拒绝、新证书更新、租户停用后返回 9012 及普通 IM 保持在线。F6 10.2 待预发，端到端握手继续由 10.3 跟踪。总体进度 28/73。 [回归记录](../bugfix/BugFix-20261129-sdk-certified-peer-registration.md)
- 在 `5457d277` 复现了 WASM `host,im,p2p` 邮箱类型编译错误。修复后 4 项 Chrome 合同通过，涵盖浏览器邮箱可用及宿主发现返回 9012。 [浏览器回归](../bugfix/BugFix-20261129-sdk-wasm-mailbox-affinity.md)

## 2026-11-29 · F6 10.3 原生 P2P 双向设备认证

- `mp-p2p/1` 首个双向流使用平台证书、随机挑战及 QUIC 连接派生值完成相互证明。双向证书验证通过后接受载荷。
- 真实 Iroh 回环覆盖 1 KiB 载荷、地址票据与端点不符、跨宿主证书及上一连接证明的重放拒绝。共通过 18 项认证、传输、发现及邮箱回归。F6 10.3 完成，总体进度 29/73。应用级接入和宿主导出由 10.4 继续跟踪。 [回归记录](../bugfix/BugFix-20261129-sdk-iroh-device-handshake.md)

## 2026-11-29 · F6 10.4 应用直连身份

- `AppSession::p2p_certificate_identity()` 关联已认证 Wire2 设备和配置的 Auth issuer。原生 `p2p` 构建可验证证书，`p2p-iroh` 构建可将身份用于直连传输。
- 实际本地 PG17 与 WSS 验证签发公钥匹配、无匹配公钥时拒绝、租户停用后返回 9012，以及普通 IM 断线后补齐五条消息。JWKS 使用本地 HTTP 夹具发布实际签发公钥。总体进度 29/73。 [回归记录](../bugfix/BugFix-20261129-sdk-p2p-issuer-identity.md)

## 2026-11-29 · F6 10.1 平台 P2P 门控与 10.4 在线发现

- 原生 `AppSession.p2p().discover()` 复用当前绑定和 Wire2 在线目录。两实例通过本地 Auth、PG17 和 WSS 验证新端点和续期、当前设备排除、权限拒绝及解绑后的句柄失效。
- `tree/p2p-carrier` 校验原生与 WASM 依赖图。实际 Chrome 用启用 `p2p-iroh` 的产物验证应用门面和宿主事件都返回 9012，IndexedDB 合同通过。F6 10.1 完成，总体进度 30/73。F6 10.4 继续推进直连、发送、订阅和宿主导出。

## 2026-11-29 · F6 10.4 绑定应用的原生监听端点

- `P2pClient::listen` 在 SDK 执行器上启动认证 Iroh。端点注册和握手共用当前设备证书，调用取消、票据结束以及登记到期触发本地关闭。
- 独立 SDK 进程经实际 Auth、PG17 和 WSS 验证并发启动复用端点，另一个绑定账号在在线目录发现该端点，解绑后原句柄返回 9010。当前目录登记使用 120 秒有效期。F6 总体进度 30/73。

## 2026-11-29 · F6 10.4 两进程直连收发

- 原生 `connect` 使用网关最新端点并完成认证握手。`send` 核对流回执，`receive` 按当前应用和目标设备过滤，发送者标识取自证书。
- 两个独立 SDK 进程经真实本地 Auth、PG17、WSS 和 Iroh 传递 1 KiB，相同载荷与 trace ID 通过验收。拒绝跨应用输入及超长载荷，解绑后旧连接返回 9010。Iroh、发现和邮箱回归 18 项通过。进度 30/73。 [回归记录](../bugfix/BugFix-20261129-sdk-p2p-stream-receipt.md)

## 2026-11-29 · F6 10.4 在线设备订阅

- 原生 `on_peer` 提供 Found 和 Lost，按应用、账号与设备跟踪目录变化。解绑或票据关闭时取消等待。
- 双进程 PG17/WSS/Iroh 验收覆盖 1 KiB 收发、已登记设备上线、测试夹具将目标登记置为过期后的离线事件，以及解绑时订阅返回 9010。F6 总体进度 30/73。

## 2026-11-29 · F6 10.5 离线密文投递

- 已认证的 Iroh 连接失联时，`P2pConnection::send` 通过当前 Wire2 设备提交相同密文和 trace ID。SDK 使用 15 秒直连回执窗口和 24 小时邮箱有效期。
- 双进程本地验收实际关闭目标设备并返回 `Queued`。PG17 核对 1 KiB 密文、发送端和目标账号设备及 trace ID。普通 IM 断线仍通过五条差量补齐。F6 总体进度 30/73。

## 2026-11-29 · F6 10.5 目标设备邮箱同步

- `P2pClient::mailbox_sync` 从当前 Wire2 设备拉取待处理密文。应用处理后确认该批；SDK 重新核对设备范围。已删除条目的重复确认返回缺失 ID。
- 保持相同设备身份重启接收端后，真实本地 Auth、PG17、WSS 和 Iroh 验证 `queued=1 received=1 replayed=1`。发送设备的邮箱为空。目标设备确认后再次拉取为空，旧版邮箱与认证传输 11 项回归通过。F6 10.5 完成，总体进度 31/73。

## 2026-11-29 · F6 10.6 原生 SDK 回归

- `cargo test --locked -p mp-sdk-core --features p2p,p2p-iroh` 覆盖 66 个测试目标，1,511 项通过、69 项跳过、0 失败。P2P 专项 97 项通过，包含两项 feature 门控。
- 平台 P2P 双进程夹具按实际 PG17/WSS 方式另行执行并通过。旧版外部服务测试及预留 E2EE 沿用各自的测试条件。F6 10.6 完成，总体进度 32/73。

## 2026-11-29 · F6 4.10 原生宿主桥导出

- UniFFI 的 `host` feature 提供原生构建、启动与绑定、四个宿主桥入口及设备签名回调。Foundation 首次初始化使用网络为零，成功后释放构建器持有的原始宿主密钥。重复构建复用同一宿主。
- 两项原生测试及八项 UDL 门控通过。Swift 与 Kotlin JVM 生成调用样例编译通过。当前 WASM 包在真实 Chrome 调用四个入口，Auth、PG17 与 WSS 返回五个桥事件和两次设备签名。F6 4.10 完成，总体进度 33/73。 [生成回归](../bugfix/BugFix-20261129-sdk-uniffi-filtered-udl.md)

## 2026-11-29 · F6 10.4 原生宿主 P2P 导出

- `@feature(p2p)` 将 `AppSession.p2p()`、发现、监听、连接、发送、接收、设备订阅和邮箱批次接入原生宿主。Iroh 直连由 `p2p-iroh` 提供。
- Kotlin JVM 调用样例编译通过。由 UDL 生成并链接原生 SDK 的 Swift 夹具在本地 Auth、PG17、WSS 和 Iroh 环境中用两个进程完成 1 KiB 收发与 Found/Lost，再验证 `queued=1 received=1 replayed=1`。F6 10.4 完成，总体进度 34/73。

## 2026-11-29 · F6 6.3 小程序受信请求

- 原生和 Web 宿主通过异步桥接调用受信 HTTP 内核，按启动票据检查 HTTPS 域名和端口。需要凭据的请求使用当前应用和设备签发的最小 `openid` scope。
- 原生绑定会话 34 项和桥请求单测 3 项通过。实际 TLS 断开返回 9001，执行中取消返回 9003，监听窗口无补发。Chrome 在本地 Auth、PG17 和 WSS 夹具内从真实 TLS 握手失败收到 9001，继续收到五个 IM 就绪桥回调。小程序 JS 23 项测试和类型检查通过。F6 6.3 完成，总体进度 35/73。 [桥接回归](../bugfix/BugFix-20261129-sdk-trusted-request-bridge.md)

## 2026-11-29 · F6 4.9 宿主映射账号续期

- Rust 和生成的宿主绑定提供异步续期。已绑定的同账号保持应用会话，两个并发更新共用一次设备挑战。拒绝后进入重新认证，下一次成功签发可重新绑定。账号变化清除旧绑定、设备会话和启动票据。
- 原生绑定会话 36 项、Foundation 合同 4 项通过。生成的 Swift 和 Kotlin JVM 调用样例通过编译。Chrome 在本地 Auth 夹具与 PG17/WSS 上验证两路续期一次签名、5 个 IM 就绪桥回调和 `onHostLogout` 后的 `unbound` 状态。F6 4.9 继续跟踪 Native 服务端退出，总体进度 35/73。 [续期回归](../bugfix/BugFix-20261129-sdk-host-token-rotation.md)

## 2026-11-29 · F6 2.6 IM 节点发现传输

- 节点发现读取 `help.getDcOptions` 和回退 `help.getConfig`，复用账号与同步使用的异步 RPC 传输。协议传输管理请求回执，平台适配器解析节点配置。已有群组模块导出兼容调用路径。
- 原生 IM 库测试 1,109 项通过，7 项沿用默认忽略标记。原生 FFI 和 WASM Host 编译通过。Host 和 WASM 非 IM 依赖树均无 `mp-im-protocol`。F6 2.6 完成，总体进度 36/73。 [迁移结构](../detailed-design/migration/sdk-fork-plan.md)

## 2026-11-29 · F6 4.9 Native 登出

- Native SDK 模式在本地清除设备会话、应用凭据和启动票据后，调用 Auth 登出。Auth 只撤销当前原生设备的会话和 OAuth 族，另一设备、公钥与清单令牌保留。
- 受限 PG17 设备会话和设备公钥合同各 3 项通过。SDK 绑定会话 37 项与 Foundation 合同 4 项通过。生成的 Swift、Kotlin JVM 示例与 Web Host 均通过编译。F6 4.9 完成，总体进度 37/73。Native 注册和登录端口由 F6 4.7 跟踪。 [登出回归](../bugfix/BugFix-20261129-native-device-logout.md)

## 2026-11-29 · F6 2.5 群组与频道门控

- 群组、频道和对等会话在 Rust 中由 `im-group` 导出。IM 单独构建可访问账号与共享 RPC。旧原生和 Web `MessagingClient` 接线启用群组与频道。
- 原生仅 IM 的库测试 902 项通过，启用 `im-group,p2p,animation` 的库测试 1,121 项通过。Rust 导出探针验证两种构建，原生 FFI 与 WASM Host 通过编译。F6 2.5 完成，总体进度 38/73。

## 2026-11-29 · F6 9.7 宿主应用登记推送令牌

- Kotlin、Swift 和 Web 宿主的绑定 `AppSession` 提供异步 `registerPushToken`，复用应用的 IM 连接和设备归属。宿主退出继续走 `MpSdk.onHostLogout`。
- Chrome 在同一 Auth、PG17 和 WSS 夹具验证端点归属从 1 变为 0，退出后的旧会话返回 9010。原生 Core IM 的实际 WSS 登记和退出回归通过。生成的 Swift 和 Kotlin JVM 调用样例通过编译。
- Web Host 无 IM 构建通过。原生 FFI 无 IM 构建仍触发旧 `SdkClient` 的编译门槛，由 F6 2.9 和 7.2 跟踪。
- 平台 ScyllaDB 与真机推送继续按 F6 9.7 和 F5 8.2 跟踪。F6 已完成 38/73。

## 2026-11-29 · F6 7.2 原生宿主无 IM 构建

- 原生 FFI 的 `host,rustls-tls` 可单独启用。该产物提供 `MpSdkBuilder`、`AppSession` 和媒体端口。旧集成客户端、Dart 兼容 ABI、Wire2 配置及文件协议诊断随 IM feature 编译。
- 无 IM 的 68 项库测试和 2 项宿主合同通过。生成的 Swift 和 Kotlin JVM 均通过实际动态库启动与停止探针。原生产物编译和依赖树反向断言通过。F6 仍为 38/73，7.2 继续跟踪强类型门面与旧 API 迁移。 [构建与验收记录](../bugfix/BugFix-20261129-sdk-native-host-without-im.md)

## 2026-11-29 · F6 12.1 原生应用 IM 入口

- Swift 和 Kotlin 导出异步 `AppSession.im()`。绑定复用当前应用的 Wire2 会话和发件箱。断线后可入队，同一绑定重开后恢复投递。宿主退出收回应用句柄的授权。
- 原生 FFI 171 项库测试和 2 项宿主合同通过。两个原生绑定在本机 Auth、WSS 和 PG17 验证双向发送回执、队列重放、幂等和推送解绑。F6 仍为 38/73，宿主 demo 与预发验收由 12.1 跟踪。 [原生宿主合同](../bugfix/BugFix-20261129-native-bound-im-client.md)

## 2026-11-29 · F6 9.5 与 12.1 原生私聊历史

- Swift 与 Kotlin 导出异步历史分页，保留 64 位消息位置、编辑后文本和完整 ProtoJSON。原生应用暂停或遇到可恢复的断链时，仍可按当前票据读取已验证覆盖的历史。
- Auth、PG17 和 WSS 实库合同验证双宿主重连读取五条离线消息、暂停后重复读取、退出后拒绝和 TCP 断链的 PTS 补齐。F6 仍为 38/73，真机宿主演示与预发继续验收。 [历史读取合同](../bugfix/BugFix-20261129-native-im-history.md)

## 2026-11-29 · F6 9.5 与 12.1 原生私聊消息订阅

- Swift 与 Kotlin 宿主可以在打开 IM 前订阅应用票据。已提交的实时消息和差量消息由同一订阅接收。监听器积压会触发历史恢复提示。
- 本机双宿主 Auth、PG17 和 WSS 合同验证在线通知、五条离线消息顺序回调、重复取消和退出终止。F6 仍为 38/73，移动宿主演示与预发继续验收。 [订阅合同](../bugfix/BugFix-20261129-native-im-message-subscription.md)

## 2026-11-29 · F6 12.1 Swift 双宿主实库联调

- macOS 运行两个静态链接生成 Swift SDK 的进程。本地 Auth 验证设备签名，PG17 与 WSS 验证在线双向发送和回调。网关切断收件端 TCP，Swift 报告离线后，另一账号成功提交五条私聊。
- 收件端重连后通过原订阅按序收到五条，随后用历史页核对同一批消息位置。退出使旧句柄的历史读取失效。成功回执为 `BOUND_SWIFT_IM_PASS hosts=2 online=2 offline=5 history=5`。F6 仍为 38/73，移动宿主演示与预发继续验收。 [Swift 合同](../detailed-design/sdk/bindings.md#swift-私聊实库合同)
- 同一 PostgreSQL 测试目标的默认组通过 22 项，4 项需单独运行。Swift 合同已单独通过。复用进程驱动的原生 P2P 合同也通过 1 KiB 直连、离线邮箱与确认回归。

## 2026-11-29 · F6 12.1 Kotlin JVM 双宿主实库联调

- 两个 Kotlin/JVM 进程使用生成的 UniFFI/JNA 绑定。设备签名由 JDK 21 Ed25519 提供，WSS 网关验证平台凭据和双向私聊。
- 网关实际切断一端的 TCP，重连后原订阅按序收到五条离线消息，历史页位置一致，退出后旧句柄被拒绝。成功回执为 `BOUND_KOTLIN_IM_PASS hosts=2 online=2 offline=5 history=5`。F6 仍为 38/73，移动设备与预发继续验收。 [Kotlin 合同](../detailed-design/sdk/bindings.md#kotlin-jvm-私聊实库合同)
- PostgreSQL 合同默认组 22 项通过，包含共享进程驱动下的 P2P 直连和离线邮箱。另有 5 项需单独运行，生成的 Swift 与 Kotlin 两项均已单独通过。

## 2026-11-29 · F6 7.3 Android ARM64 AAR

- Android 打包启用宿主入口，使用同次目标构建的过滤 UDL 生成 Kotlin。默认只打包 `arm64-v8a`，发布可用 `--all-abis` 加入其余两个 ABI。POM 验证坐标 `co.mp:mp-sdk:0.1.0`。
- ARM64 AAR 的 1,097 个 UniFFI 符号与生成绑定一致。Gradle 单测 53 项通过，1 项因缺少演示视频夹具跳过。已验证 `MpSdkBuilder.build`、`MpSdk.bindApp` 和 `AppSession.im` 为 suspend。F6 仍为 38/73，Keystore、另外两个 ABI 和移动宿主实库验收继续跟踪。 [构建与验收记录](../bugfix/BugFix-20261129-android-platform-im-aar.md)

## 2026-11-29 · F6 7.3 Android Keystore

- 实现 AndroidKeyStore 加密存储和原子写入。默认测试 APK 的 P2P 邮箱断言移入可选源集，同一套件仍执行消息恢复断言。
- API 34 ARM64 模拟器默认套件 15 项通过，1 项因视频夹具缺失跳过。实际原生 SDK 能使用从 Keystore 重新加载的 Wire2 密钥完成启停。Debug 与 Release Gradle 单测各 53 项通过，ARM64 AAR 中已确认新存储类。F6 仍为 38/73，另两个 ABI 的发布验收和移动宿主实库联调继续跟踪。 [验收记录](../bugfix/BugFix-20261129-android-keystore.md)

## 2026-11-29 · F6 12.1 Android 双宿主实库联调

- API 34 ARM64 模拟器内的两个 SDK 实例经 Auth 换凭据，通过本地 PostgreSQL 17 和 WSS 完成私聊。两个实例使用独立的 SQLite 目录和 Keystore 条目。断开收件端 TCP 后，原订阅在重连时按序收齐五条离线消息，历史页位置一致。退出使旧句柄读取失效。
- Android 复跑回执为 `BOUND_ANDROID_IM_PASS hosts=2 online=2 offline=5 history=5`，Kotlin JVM 复跑通过。F6 仍为 38/73，预发、移动宿主演示及真机推送验收继续跟踪。 [验收记录](../bugfix/BugFix-20261129-android-wire2-im-contract.md)

## 2026-11-29 · F6 7.9 Android 发布产物检查

- CI 已接入三 ABI 构建、Kotlin 单测、ELF 与 JNI 导出检查、Rust 与 Maven 版本核对及产物上传。Gradle 复用原生编译的 NDK 路径和版本。
- 本机 ARM64 AAR 及 POM 通过检查，四项发布校验回归通过。GitHub SDK 工作流仍处于手动停用状态。三 ABI 的远程验收与各平台发布仍待完成，F6 为 38/73。 [验收记录](../bugfix/BugFix-20261129-android-release-aar-gate.md)

## 2026-11-29 · F6 9.7 平台推送令牌双库合同

- WSS 合同使用 PostgreSQL 平台授权，分别接入 PostgreSQL 或 ScyllaDB 端点仓储。两名宿主经 `AppSession.im()` 验证登记、换绑、幂等、断线退出和设备隔离。
- PostgreSQL 专项和默认合同组通过，默认组 23 项通过。Scylla feature 编译通过，Docker Engine 无响应，双库实测仍待执行。F6 为 38/73。 [验收记录](../bugfix/BugFix-20261129-platform-push-lifecycle.md)

## 2026-11-29 · F6 8.1 与 8.2 动画门控和测试

- 修正动画时钟推进和解析缓存回收。动画专项 14 项通过，SDK 套件 391 项通过，51 项沿用原有忽略配置。公开动画产物含播放器符号，`nm` 无 rlottie 命中。
- Kotlin 绑定验证动画 feature 的开关。8.1 和 8.2 完成，F6 为 40/73。APNG 与媒体门面仍由 8.3 跟踪。 [验收记录](../bugfix/BugFix-20261129-animation-clock-and-cache.md)

## 2026-12-02 · F6 9.7 SDK 推送令牌验收

- 用 `6185a3a8` 的测试程序复验真实 WSS 与受限 PostgreSQL 平台授权。PostgreSQL 17.12 和隔离 ScyllaDB 5.4.9 的端点合同各通过一项。两条路径均验证两名宿主登记、一次换绑、版本幂等、断线退出及另一宿主隔离。
- Swift 类型检查和 Android API 36 下的 Kotlin 绑定编译通过。Dart 通过原生 FFI 及本机 WSS 验证签名、登记、续期、退出清理和旧句柄拒绝。F6 9.7 关闭，F6 为 41/73。供应商推送送达继续按 F5 8.2 与 F6 12.2 验收。 [验收回执](../gates/evidence/f6-local-push-6185a3a8/receipt.json)

## 2026-12-02 · F7 11.1 Web demo 本机分发

- Web demo 可用本机同源入口接入已配置的分发服务。WASM 签名的路径、查询参数、头和 body 保持原样。服务端回归初次运行因强制进入 `startMockDist` 而读取了未传入的样本路径，接入后通过。
- Chrome 使用真实 `mp-server/miniapp-distribution`、隔离 PostgreSQL 17.12 及回环 CDN 夹具。设备登记、启动检查、清单读取均返回 200，取得 `mplt_` 后渲染示例首页并读到启动参数。mock 浏览器回归、两项服务端合同与 13 项 Web 宿主单测通过。 [本机回执](../gates/evidence/f7-local-web-dist-cb72ccc3/receipt.json)
- F7 仍为 31/67。11.1 还需由正式种子命令发布样本，并完成三个原生 demo 和预发验收。 [任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)

## 2026-12-02 · F7 12.1 Web 应用会话 IM

- 生成的 `WasmAppSession.im()` 实现发送、发送状态、历史和断开。消息订阅绑定当前启动票据，重连复用同一已验证账号与设备的同步游标。
- Chrome 双宿主经本机 Auth 和 Wire2 在线互发两条、断线补齐五条。验证回调顺序、规范历史位置、跨账号历史拒绝和退出清理。原生应用会话重连回归通过。关闭 IM 的 WASM 构建通过编译检查，启用 IM 的生成类型通过 TypeScript 严格检查。
- F7 仍为 31/67。Web demo 的界面接线及三个原生 demo 继续由 12.1 跟踪。 [本机回执](../gates/evidence/f7-local-web-bound-im-ba09feea/receipt.json)

## 2026-12-02 · F7 12.1 Web demo 私聊屏

- 启用 Wire2 配置后，Web 演示用当前 Dimina 启动票据绑定宿主账号。回环代理按配置转发 Auth 请求，分发转发继续排除账号授权头。
- 两个 Chrome 页面启动真实 Dimina 视图。界面双向收发两条、重连补齐五条，关闭后清空会话。实库使用本机 PostgreSQL 17.12，OAuth 和 Wire2 经过实际服务，启动与清单由分发夹具提供。
- F7 仍为 31/67。三个原生 IM demo 和物理双设备验收继续跟踪。 [界面联调回执](../gates/evidence/f7-local-web-im-demo-3aaa9e42/receipt.json)

## 2026-12-02 · F6 7.1 原生绑定特性标记

- 修复格式错误的特性标记导致可选声明泄漏。15 项过滤测试及当前 UDL 的 64 种组合均通过。精简宿主与 IM/P2P 宿主生成了 Swift、Kotlin 绑定。
- F6 仍为 45/73。组聊与加密声明的独立门控和原生构建继续由 7.1 跟踪。 [回归记录](../bugfix/BugFix-20261202-sdk-udl-feature-markers.md)

## 2026-12-02 · F6 7.8 原生 SDK 管理面路径扫描

- 最近的 Android APK、AAR 和 iOS 模拟器 xcframework 复现了管理面路径混入。宿主在编译期选择分发和 OAuth 前缀后，新编译的契约对象和含 IM/P2P 的 SDK 核心库均为零命中。
- SDK 工作流已加入 Android、Swift 和 Dart 产物扫描。跨目标重新打包和 CI 回执待验，F6 仍为 45/73。 [回归记录](../bugfix/BugFix-20261202-native-sdk-management-paths.md)
- 本机重试链接成功。macOS ARM64 Dart 动态库三个管理路径零命中，实际加载和 SDK 原生生命周期、KV 五项测试均通过。
- 修复 Swift 打包时的目标 SDK 选择。继承旧 `SDKROOT` 的四目标回归通过，真实链接探针以 iOS Simulator 27.2 SDK 链接 Security Framework。 [工具链回归](../bugfix/BugFix-20261202-xcframework-sysroot.md)
- ARM64 模拟器 Swift xcframework 和配套 Swift 类型检查通过。该切片启用了 IM 与 Iroh，三个管理面路径均零命中。 [产物回执](../gates/evidence/f6-local-swift-native-surface/receipt.json)
- Android ARM64 发布 AAR 和签名演示 APK 的管理面路径零命中。AAR 与 APK 包含同一原生库，AAR 校验 1,181 个 UniFFI 导出和 Maven 坐标。 [产物回执](../gates/evidence/f6-local-android-native-surface/receipt.json)
- macOS ARM64 与 iOS 设备 ARM64 Release 静态库零命中，Swift 程序通过 macOS 静态链接验证。Cargo Release 动态库复现加载失败，本机同源重链保留 1,248 个导出并通过三项 Dart 测试。 [Release 回执](../gates/evidence/f6-local-swift-release-d163615f/receipt.json)
- 完整 Swift Release xcframework 通过三切片架构和路径扫描。SwiftPM 本机 35 项通过、4 项跳过。标准 macOS 动态库打包、Dart Linux 和 CI 验收继续跟踪。
- 标准 Dart macOS ARM64 Release 打包已通过。修复 Cargo 产物目录及 Darwin 后置裁剪，包内库保留 1,175 个外部定义符号，三个管理面路径均为零。七项 Dart 原生测试通过。F6 仍为 45/73，7.8 的 Dart Linux 和 SDK 工作流继续跟踪。 [Dart Release 回执](../gates/evidence/f6-local-dart-macos-release-4ce9301e/receipt.json)
- Dart Linux x86-64 Release 通过本机离线 Docker 构建、C ABI 加载、管理面路径扫描和七项 Dart 原生测试。F6 仍为 45/73，7.8 的 GitHub SDK 工作流门禁仍需验收。 [Linux Release 回执](../gates/evidence/f6-local-dart-linux-x64-3f76a6d9/receipt.json)

## 2026-12-04 · F6 7.9 宿主 SDK 版本预检

- SDK 发布候选源码版本统一为 `0.1.0`。CI 已配置检查，本机 12 项 Python 检查、6 项静态和工具链测试通过。修复了 Swift 打包测试中的 Cargo 模拟输出，继续验证四个 Apple 目标的 SDKROOT。
- SwiftPM 在本地 Git 夹具中解析纯语义化标签成功，原文档的 `ios-v` 标签无法满足精确版本依赖。F6 当前为 48/73。7.9 继续跟踪发布渠道实物和运行时请求头。 [验收记录](../bugfix/BugFix-20261204-sdk-release-preflight.md)
- 从 `6f51d1bc` 编译并生成 Web 宿主 npm 包。独立消费者离线安装成功，公共导出和类型入口均在包中。包版本与现有 Maven POM 同为 `0.1.0`。 [本机包回执](../gates/evidence/f6-local-sdk-version-6f51d1bc/receipt.json)
- 原生 SDK 的资料 GET 与授权 DELETE 补齐 `X-SDK-Version`。回环验证包括原有签名 POST 和 IM 凭据兑换。Chrome 和 WebKit 各捕获 14 个版本为 `0.1.0` 的平台请求，与 WASM 导出版本和 npm 清单一致。7.9 保持待实际发布验收。 [请求头回归](../bugfix/BugFix-20261204-sdk-platform-version-header.md)
- SwiftPM 预发布打包生成含远程二进制配置的仓库目录、独立三切片 ZIP 与语义化标签回执。SwiftPM 本机解析和真实 ZIP 校验通过。当前工作区头文件与旧二进制不符时，打包命令拒绝生成产物。 [打包命令](../detailed-design/sdk/bindings.md#swiftpm-发布制品) · [本机回执](../gates/evidence/f6-local-swiftpm-stage-20261204/receipt.json)
- Web 宿主 npm 预发布制品已按核心版本重建。在带鉴权的回环 registry 验证受限发布、`next` 标签、下载以及独立消费者导入。匿名读取被拒绝。 [打包命令](../detailed-design/sdk/bindings.md#web-宿主-npm-制品) · [本机回执](../gates/evidence/f6-local-npm-stage-20261204/receipt.json)

## 2026-12-04 · F6 2.9 Web 宿主与原生隔离矩阵

- 显式验证带 IM 和基础版 Web 宿主，两个 WASM 构建通过。基础版不解析 `mp-im-protocol`，选配 IM 的构建包含协议依赖。三种原生管理 feature 均以约定的编译诊断拒绝。
- SC-04 现在正确记录 Cargo 依赖图读取失败。现有 Web 宿主与 native 隔离检查已加入 SDK CI 配置，完整移动端与控制台矩阵待验。 [矩阵回归](../bugfix/BugFix-20261204-sdk-feature-matrix.md)
