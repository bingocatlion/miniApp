# 独立 Web IM 能力台账

更新日期为 2026-12-20。初始设计基于 `0466211e`，下表记录当前独立网关目录、生成 WASM 和本地浏览器验收。实际可用的能力须通过对应的浏览器及网关验收。表内的仓库相对链接供在同版本工作树中复核。

认证约定参考 [`mp-im` 服务详细设计](../detailed-design/services/mp-im.md) 与 [WASM Web SDK 类型](../../sdk/bindings-wasm/typescript/index.d.ts)。浏览器已接通登录、Wire2、用户名搜索、私聊、普通群、附件、通知和设备认证通话。本表其余能力仍分别登记验收状态，不由协议声明推断可用。

## 独立网关已注册方法

`mp-im-gateway` 在 `crates/mp-im/src/bin/mp-im-gateway.rs` 装配独立 Wire2 认证、设备令牌、P2P 邮箱、通话和输入状态。`rpc_policy.rs` 登记 44 个默认认证方法。启用附件存储后增加 6 个代理读写与分片方法，启用预签名直传后再增加 5 个单对象与分片直传方法。网关启动时核对目录与实际处理器。服务配置由网关和同源身份宿主注入。 [网关注册目录](../../crates/mp-im/src/bin/mp-im-gateway/rpc_policy.rs)

| 方法 | 修改 | WASM/浏览器入口 | 状态与证据 |
|---|---:|---|---|
| `initConnection`、`messages.getDhConfig` | 是/否 | `configureProtocolRuntimeFromPlatform(...)` | 三账号真实设备证明、Noise、Wire2 协商及实例隔离通过。 |
| `users.getFullUser` | 否 | `MessagingClient.getImUserProfile` | 实例级资料，ID 保留字符串。用于读取自己的用户名，以及打开私聊头像后重新读取对方昵称和用户名。 [联系人资料回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-profile.json) |
| `contacts.search` | 否 | `MessagingClient.searchImUsers` | 已登录账号按用户名或昵称查询，目标账号退出后仍可被查找。设备作用域及用户名回填有独立合同。 [用户搜索 API](../../web/apps/im/docs/user-discovery-api.md) |
| `account.registerDevice`、`account.unregisterDevice` | 是 | `registerPushToken` 使用原生推送供应商 | 设备令牌 RPC 已注册。浏览器核验和退出当前设备使用 Auth 会话接口。退出响应丢失后复核原会话。 [退出回执](../../openspec/changes/standalone-web-im/evidence/local-web-logout-recovery.json) |
| Auth `GET /oauth2/session`、`POST /oauth2/session:logout` | 否/是 | 账号与设备面板、退出登录 | 当前账号可查看本设备的授权有效期，绑定不匹配时关闭工作区。已验证同一设备切换账号的历史、草稿、待发队列及附件预览地址隔离。 [身份验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-identity-scope-acceptance.json) |
| Auth `GET /oauth2/session/devices`、`POST /oauth2/session/devices:logout` | 否/是 | 账号与设备面板的其他设备 | 原生账号在当前宿主查看绑定设备，按已确认版本退出另一设备。Chromium 和 WebKit 使用生成 WASM 经真实 Auth 和 Wire2 确认目标断连和当前设备继续收发。 [双设备 Wire2 回执](../../openspec/changes/standalone-web-im/evidence/local-web-managed-device-wire2.json) |
| `messages.send`、`messages.getInbox`、`messages.ackInbox` | 是 | `queueWire2Text`、outbox 查询和消息 listener | 双浏览器中文/emoji 双向文本及离线留言恢复通过；确认丢失后刷新复登用同一发送 ID 重放，双方历史只有一条。其余故障与隔离继续验收。 |
| `messages.getDialogs`、`messages.getPeerDialogs`、`messages.getHistory`、`messages.readHistory` | 是/否 | `get_local_dialogs_page`、`getHistory`、`markRead` | Web 会话、真实已读和历史分页通过。真实私聊列表续页覆盖首屏资料拒绝、授权结果、草稿恢复、真实收发和实时更新后保留已加载页。 [私聊续页回执](../../openspec/changes/standalone-web-im/evidence/local-web-private-dialog-pages-live.json) |
| `messages.createChat`、`messages.addChatUser`、`messages.deleteChatUser`、`messages.getFullChat` | 是/否 | 原生 SDK 和 Web 绑定使用 `createWire2BasicGroup`，按已确认的账号和设备保存未确认的创建操作。 | 独立 Wire2、Chromium 和 WebKit 已装配并验收创建、邀请、移除及当前群查询。受限实库覆盖资格、操作回执、提交后通知与重放。 [网页建群回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-creation.json) [Docker 群矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| `messages.getFullChat`、`messages.addChatUser`、`messages.deleteChatUser`、`messages.editChatAdmin` | 是/否 | Web 绑定源码提供 `getWire2BasicGroupRoster` 和 `changeWire2BasicGroupMembership`。 | 群成员面板按当前名单角色展示操作。同键重放、失权关闭和真实三账号网页提交已通过 Chromium/WebKit 矩阵。 [群成员回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-roster.json) [Docker 群矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| `messages.editChatTitle`、`messages.editChatAbout` | 是 | 网页成员面板与源码入口 `editWire2BasicGroupInfo` 分别保存名称和简介。 | 三账号原生联验及 Chromium/WebKit 网页矩阵覆盖同应用权限、在线传播及断线补齐。 [群资料回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-info.json) |
| `updates.getState`、`updates.getDifference` | 否 | SDK 实例内部同步和更新订阅 | 独立 Auth、WSS、Chromium 和 WebKit 已通过同页重连、刷新后补拉、全宽标识、群历史恢复和同一发送 ID 去重。 [私聊重连回执](../../openspec/changes/standalone-web-im/evidence/local-private-reconnect.json) [Docker 群矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| `messages.setTyping` | 是 | 实例级 `setWire2Typing`、离线清除及短时提示 | 私聊和普通群已通过原生 SDK 联验。普通群按当前成员跨节点投递，网页按成员独立清除提示。真实浏览器写入已在 Chromium/WebKit Docker 消息矩阵中通过。 |
| `messages.toggleDialogPin` | 是 | 实例级 `setWire2DialogPinned`，会话页读取 `pinned_order` | 私聊与普通群在同账号内共用排序。普通群只允许当前成员设置自己的置顶，离群清除。浏览器操作已在生成包的 Chromium/WebKit Docker 矩阵中通过。 |
| `messages.markDialogUnread` | 是 | 实例级 `setWire2DialogUnread`，会话页读取 `is_unread_mark` | 现有私聊及普通群的账号级标记与 SEQ 在同一事务提交。浏览器提交依赖包含该导出的 WASM。 |
| `messages.search` | 否 | 实例级 `searchWire2Messages`，由 `getHistory` 定位命中的消息 | 独立网关使用当前会话的可见历史，支持私聊与普通群的正文和附件说明。空搜索页也可附带下一页游标。浏览器操作已在生成包的 Chromium/WebKit Docker 矩阵中通过。 |
| `messages.send` 的规范回复 | 是 | `queueWire2TextReply`，私聊和普通群使用已提交的完整序号 | 网关在当前可见历史内解析原作者和消息键。真实浏览器发送已在 Chromium/WebKit Docker 消息矩阵中通过。 [群回复回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-reply.json) |
| `messages.send` 的规范转发 | 是 | `queueWire2Forward`，历史响应包含服务端核验的 `forwardOrigin` | 网关按来源可见区间和目标发送权限转发。已提交附件继续使用原存储对象。网页版发起转发已在生成包的 Chromium/WebKit Docker 矩阵中通过。 |
| `messages.send` 的规范文本编辑 | 是 | `queueWire2TextEdit`，历史返回编辑修订与完整注解位置 | 网关验证原作者和群历史授权。网页保留草稿并等待已提交修订；真实网页写入已在生成包的 Chromium/WebKit Docker 消息矩阵中通过。 |
| `messages.send` 的规范撤回 | 是 | `queueWire2Retract` 持久队列与 `DELETE` 关系 | 历史、搜索、差量和附件读取按提交后的范围投影。网页确认入口已接线，真实网页写入已在生成包的 Chromium/WebKit Docker 消息矩阵中通过。 |
| `messages.send` 的规范回应 | 是 | `queueWire2Reaction` 持久队列与 `REACTION` 关系，历史含 `reactionAsOf`、`reactions` | 私聊和普通群按原消息可见性校验。计数和当前账号选择通过同一事务投影到全宽 PTS，网页提交已在生成包的 Chromium/WebKit Docker 消息矩阵中通过。 |
| `p2p.peerRegister`、`p2p.peerList`、`p2p.peerGetEndpoint`、`p2p.peerUnregister` | 是/否 | Web 绑定源码提供 `registerWire2RelayCallEndpoint` 与 `listWire2CallDevices`。登记复用 Auth 证书和原设备签名。 | 真实 Auth、Wire2、Chromium 和 WebKit 验证中继端点登记、指定账号发现、发现后实际投递、同账号其他设备凭据拒绝和精确撤销。 [端点验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-registry.json) [Docker 通话矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| `p2p.mailboxPutBatch`、`p2p.mailboxGetState`、`p2p.mailboxPull`、`p2p.mailboxAckDelete`、`p2p.mailboxClearExpired` | 是/否 | `p2p` 绑定源码提供实例级 `MessagingClient.pullWire2P2pMailbox` 及批次确认。 | 原生 SDK、Chromium 和 WebKit 经真实 Auth/WSS 验证离线邀约重投、设备隔离、重复确认和重新连接后的邮箱清理。 [设备邮箱回执](../../openspec/changes/standalone-web-im/evidence/local-web-bound-p2p-mailbox.json) [Docker 通话矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| `p2p.callRequest`、`p2p.callAccept`、`p2p.callReject`、`p2p.callHangup`、`p2p.callSendSignal`、`p2p.callGetState`、`p2p.callGetIceServers` | 是/否 | 私聊通话界面使用设备绑定的运行时，处理设备选择、来电、拒接和 TURN 媒体。 | 真实 Auth、WSS、Chromium 和 WebKit 验证指定设备的在线与邮箱信令、TURN 中继、双向媒体、挂断和离线恢复。 [信令桥回执](../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-browser-api.json) [Docker 通话矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) [F5 任务](../../openspec/changes/f5-im-p2p-runtime/tasks.md) |
| `p2p.callPublishDeviceKey`、`p2p.callGetDeviceKey` | 是/否 | 独立网关检查发布签名与设备绑定，支持并发后的版本冲突、当前公钥及有效的历史版本查询。 | PostgreSQL 受限角色与原生网关编译已通过，SDK 及真实 Wire2 联验继续跟踪。 [目录回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-directory.json) |

证据：[`rpc_policy.rs`](../../crates/mp-im/src/bin/mp-im-gateway/rpc_policy.rs)、[`mp-im-gateway.rs`](../../crates/mp-im/src/bin/mp-im-gateway.rs)、[`MessagingClient` TypeScript 声明](../../sdk/bindings-wasm/typescript/index.d.ts)、[`Wire2HistoryPage`](../../sdk/bindings-wasm/types/wire2-history.d.ts)、[`Wire2OutboxStatus`](../../sdk/bindings-wasm/types/wire2-outbox.d.ts)。

## 缺口与跨端对照

| 能力 | 声明/其他入口 | 独立网关现状 | 需要的共享层工作与验收 |
|---|---|---|---|
| 频道与论坛 | 冻结 WASM 保留旧频道方法声明。独立网页未提供频道或论坛入口。 | 依 F5 D10 退役旧频道管理及论坛方法。两个网关保留对应的 Wire2 方法编号并返回 `METHOD_NOT_SUPPORTED`。 | 独立 WSS 合同覆盖含频道和论坛在内的全部 202 个当前退役编号。兼容宿主中仍受支持的频道历史和补差继续沿用原授权合同。 [F5 退役决定](../bugfix/BugFix-20261130-retired-im-channel-forum-routes.md) [复验回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-presence-gateway.json) |
| 联系人在线状态 | 实例级 `getImUserProfile` 的绑定源码提供可选 `presence`，联系人资料弹窗显示在线或离线。 | `users.getFullUser` 在资料授权后读取当前应用的跨节点在线视图。真实双网关验证跨节点在线、停止后离线、节点未答时省略状态及跨宿主拒绝。 | Chromium/WebKit 资料状态回归、到期重查和断线隐藏均通过，当前状态由生成 WASM 实际投影。 [网页状态回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-presence.json) [双网关回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-presence-gateway.json) [Docker 矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json) |
| 群角色管理与群消息 | 小程序 `MPIM.groupCreate/groupInvite/groupLeave` 使用现有宿主桥及其 session ID。Wire2 操作使用规范 Chat 引用。 | 角色、普通群消息、补拉及离群历史边界均有真实 Auth 和独立网关验收。`start:acceptance --group` 可准备三个账号和有权限差异的群历史。 | 生成 WASM 的 Chromium/WebKit Docker 矩阵已通过真实浏览器建群、成员操作、在线收发和断线恢复。 [群聊入口回执](../../openspec/changes/standalone-web-im/evidence/local-group-acceptance-entry.json) |
| 文件协议 | WASM `FileManager`/`FileClient` 有上传与下载队列 API，小程序 `MPFile` 通过宿主桥传递 `fileId` | 独立网关装配私有 S3 文件宿主，支持代理传输、分片、单对象预签名直传及后台回收。回环 MinIO 验证授权读取、范围、签名到期和正式引用保留 | 生成 WASM 的 Chromium/WebKit Docker 矩阵已通过粘贴、拖入、选择器、取消、分片续传、私聊及群聊收发。实际部署按目标桶政策和 CORS 配置复核。 [附件存储结项回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-storage-acceptance.json) |
| 已登录页面的桌面消息通知 | 使用标准浏览器 `Notification` 和 Wire2 当前账号更新 | 现有生成包与真实 Auth/WSS 触发 Chromium 的 `show` 事件。后台提示不包含正文或标识，点击后核验当前会话。WebKit 使用受控浏览器接口验证完整群标识和去重。 | 页面关闭后的推送由独立 Web Push 链路负责。 [通知回执](../../openspec/changes/standalone-web-im/evidence/local-web-notifications.json) |
| Web Push 与设备体验 | 关闭页面后的浏览器推送使用 PushManager 和 Service Worker，首次注册由通知开关触发。 | Chromium 通过真实 FCM 关页收件，复登后定位原消息，非参与者被拒绝。Chromium 和 Playwright WebKit 核对既有窗口确认通知地址和重复地址去重，Worker 夹具验证未确认时同页导航。Playwright WebKit 验证启用推送配置时登录、订阅启停和 HTTPS 派发。 | Safari 原生推送、系统通知栏点击与跨浏览器厂商矩阵继续验收。 [Chromium 回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-window-history.json) [WebKit 回执](../../openspec/changes/standalone-web-im/evidence/local-webkit-push-lazy-worker.json) [点击送达回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-click-delivery.json) |
| Linux Docker Web Push | 登录后同源订阅，真实 Linux 网关向容器内 HTTPS 接收服务派发。 | 干净 Docker 的 Chromium 和 Playwright WebKit 核对 Wire2 在线收件、离线加密、503 重试和 410 停用。 | Safari 真机与浏览器厂商仍需联验。 [Linux Web Push 回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-push.json) |
| Push API 拒绝时的页面通知 | 浏览器允许 `Notification` 时，可以保留打开页面期间的提醒。 | 双引擎通过真实 Wire2 验证页面提醒、同设备复登、关闭及零推送订阅写入。 | 拒绝和可见性状态由测试浏览器注入。 [页面通知回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-page-fallback.json) |
| 设备远程退出后的推送重试 | 当前 Auth 会话、目标设备和订阅版本共同决定派发资格。 | Chromium 与 Playwright WebKit 经完整 Auth、Wire2 及回环 HTTPS 服务验证旧订阅的 503 重试终止，同账号另一设备的订阅继续收件，原设备复登后新版本收件。 | 远程退出场景仍待接入真实推送厂商联验。 [远程退出推送回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-remote-revocation.json) |

小程序对照仅证明宿主桥层的行为：`sdk/miniapp-js/tests/sdk.test.ts` 覆盖小程序 session ID、group bridge 事件、文本及 `fileId` wire mapping。该测试不是 Web/Wire2 群资格或对象存储隔离的证据；验收命令为 `pnpm --filter @mp/miniapp-sdk test`。

## 浏览器认证配置与证据路径

2026-12-02 补充源码核实及实现：起始版本 `surfaces::mount_all` 没有挂载 `oauth.native.login`，只有 generated/catalog 声明；现已新增 `surfaces::native_login` 和 `repository::diesel_impl::native_login`。首条真实 PostgreSQL/HTTP 合同从 404 RED 到正确密码 200 GREEN，验证受限 `mp_auth_app` 登录下设备和当前会话的用户绑定。失败计数、锁定、设备上限、撤销并发及完整浏览器链路仍待全部通过后才能登记完成；代理模拟回执和测试种子令牌均不代替真实登录验收。

浏览器入口为 `MessagingClient.configureProtocolRuntimeFromPlatform(authOrigin, wireAppRef, deviceSession, appAccessToken, noisePrivateKey, signDeviceProof, ImEncryption.Plain)`。Rust/WASM 已实现此方法，`sdk/bindings-wasm/tests/im-platform-browser.mjs` 有真实浏览器合同脚本；本次实现前，两个公开 TypeScript 声明文件漏掉了该方法和 `ImEncryption`。现已补齐 `types/index.d.ts`、`typescript/index.d.ts`、SDK README 示例及编译型声明检查。独立页面已加载真实生成包，通过三账号 Auth/Wire2 与双账号私聊；当前使用生成 WASM，构建命令和摘要记录在本任务证据中。运行时必须配置可信 Auth origin、独立 gateway WSS/签名 keyset、wire app ref、宿主可验证的设备会话、Ed25519 signer 和 Noise 私钥；短期令牌不得进入静态构建。具体字段和签名合同见 `docs/detailed-design/services/mp-im.md` §3.1 及 `docs/detailed-design/sdk/mp-sdk-core.md` 的“浏览器发件箱”。

已有底层回归路径：

- SDK Web 会话重连：`docs/bugfix/BugFix-20261202-wasm-app-im-reconnect.md` 及 `docs/gates/evidence/f7-local-web-bound-im-ba09feea/receipt.json`。
- 浏览器受信请求与设备证明：`docs/bugfix/BugFix-20261202-browser-bridge-catalog-request.md`、`sdk/bindings-wasm/tests/im-platform-browser.mjs`。
- 小程序桥对照：`sdk/miniapp-js/tests/sdk.test.ts`。
- 独立 gateway 方法清单与装配：`crates/mp-im/src/bin/mp-im-gateway/rpc_policy.rs`、`crates/mp-im/src/bin/mp-im-gateway.rs`。

当前工作树已验证同设备单活动标签、Auth 撤销、跨账号持久缓存隔离、私聊重连、网页群聊、完整网页附件收发和经设备认证的浏览器通话。Safari 真机关页推送仍属于独立厂商范围。 [身份与缓存隔离](../../openspec/changes/standalone-web-im/evidence/local-web-identity-scope-acceptance.json) [私聊重连](../../openspec/changes/standalone-web-im/evidence/local-private-reconnect.json) [Docker WebKit 矩阵](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-build-20261220.json)
