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
