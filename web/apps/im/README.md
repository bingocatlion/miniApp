# 独立 Web IM

独立部署的 React 19 + Astryx Web IM 客户端。当前已接通 Auth 原生账号、同源身份宿主、WASM Wire2、用户名搜索、真实双向私聊、群聊、附件和已读，支持退出后的离线留言及复登恢复；布局参考 tweb。剩余浏览器差异以能力台账和验收回执为准。

私聊应用接口、历史分页、持久队列和服务层示例见 [私聊 API](docs/private-chat-api.md)。

私聊历史可显示引用，点击时可定位当前页或较早页中的原消息。查找支持取消，历史定位后可返回最新记录。发送按钮和会话草稿已接入 SDK 源码中的耐久回复入口，当前生成包支持接收和跨页定位。 [回复 API 和验收](docs/private-chat-api.md#接收端引用)

普通群复用同一个耐久回复入口。网关在当前成员的可见历史内解析目标。 [群回复 API](docs/private-chat-api.md#发送普通群回复)

私聊历史可显示收到的图片、视频、音频和文件卡片，保留文件名、大小和附言。生成的 WASM 负责历史读取与实时附件更新。 [附件消息 API 与验收](docs/received-attachments.md)

独立网关、WASM 和浏览器已验证普通群创建、成员角色、移除与重入、在线投递和断线补齐。 [群存储 API](docs/group-storage-api.md) [SDK 群操作 API](docs/group-operations-sdk-api.md) [群历史回执](../../../openspec/changes/standalone-web-im/evidence/local-app-group-history.json)

移动输入区会随有效的 VisualViewport 高度和顶部偏移调整，保留草稿、焦点和旧消息阅读位置。Chromium 和 Playwright WebKit 均通过窄屏键盘与草稿测试，并在真实 Auth/WSS 上验证私聊与撤销。Safari 真机的软键盘与读屏待验收。 [键盘可视区说明](docs/chat-viewport.md) [双引擎真实链路回执](../../../openspec/changes/standalone-web-im/evidence/local-web-real-auth-compatibility.json)

同一浏览器设备当前只允许一个活动消息标签，其余标签显示占用提示，原标签退出或关闭后可重新登录。接口、生命周期和验证见 [标签协调](docs/browser-session-coordination.md)。

页面在 Wire2 确认作用域后检查当前 Auth 绑定，通过才显示已连接。随后通过同一接口观察撤销。确认失效后关闭 SDK，清理聊天和草稿并释放设备租约，再由用户显式登录。初次查询暂不可用时可重新连接。 [身份宿主 API](docs/auth-host-api.md)

## 开发

本地 Docker 验收先执行 `pnpm --filter @mp/im-web preflight`。工作目录和 Docker 数据所在卷各需至少 20 GiB 可用空间。浏览器配置和验收回执使用系统临时目录，该路径单独测量时需至少 1 GiB。启动前各项均满足才运行限时 `docker info`，运行期间继续检查相同路径和余量。JSON 报告中的顶层 `minimumBytes` 表示构建保护余量，临时目录条目的 `minimumBytes` 表示该路径的门槛。检查失败返回退出码 1。

macOS 优先测量运行中的 Docker Desktop 虚拟机打开的磁盘镜像所在卷。探测成功但未发现打开的镜像时检查默认数据目录。探测失败或超时会返回 `storage_unavailable` 和 `probe: docker_desktop_image`，停止启动。若已确认实际存储位置，可通过 `IM_DOCKER_DATA_PATH` 指定镜像文件或数据目录。Linux rootless Docker 也使用这个配置。原生全量构建可能需要更多空间。复验命令为 `pnpm --filter @mp/im-web test:preflight`。 [Docker Desktop 磁盘镜像设置](https://docs.docker.com/desktop/troubleshoot-and-support/faqs/macfaqs/#where-does-docker-desktop-store-linux-containers-and-images)

从仓库根目录运行：

```sh
pnpm install --frozen-lockfile
pnpm --filter @mp/im-web dev
```

前端只监听 `127.0.0.1`。生产静态文件输出到 `web/apps/im/dist/`：

```sh
pnpm --filter @mp/im-web test
pnpm --filter @mp/im-web typecheck
pnpm --filter @mp/im-web build
pnpm --filter @mp/im-web test:browser
pnpm --filter @mp/im-web test:host
```

邮箱注册和验证码登录验收使用下文的本地 Auth、WSS 和迁移工具。Auth 二进制需包含原生验证码端点和 `mail_sender`。夹具在回环地址接收测试邮件，浏览器使用邮件中的验证码完成操作。测试核对邮件队列已记为送达并清除验证码。注册后，另一账号按分配的用户名查找并发出真实私聊。

```sh
node --test --test-concurrency=1 web/apps/im/scripts/browser-registration.integration.test.mjs \
  web/apps/im/scripts/browser-login-otp.integration.test.mjs
MP_BROWSER_ENGINE=webkit node --test --test-concurrency=1 web/apps/im/scripts/browser-registration.integration.test.mjs \
  web/apps/im/scripts/browser-login-otp.integration.test.mjs
```

前端单测默认最多 2 个 worker，减少本机内存峰值；资源紧张时可用 `pnpm --filter @mp/im-web test --maxWorkers=1`。完整 Docker/WASM 的 20 GiB 预检仍保持。

浏览器兼容合同覆盖登录壳、设备密钥恢复、已生成 WASM 和使用 SDK 夹具的聊天界面。先运行静态构建，再从工作树根目录运行以下命令。

```sh
pnpm --filter @mp/im-web test:browser:compat
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:browser:compat
```

测试默认用 Chromium。可用 `MP_CHROMIUM_PATH` 或 `MP_WEBKIT_PATH` 选择已安装的测试浏览器可执行文件。真实多账号收发使用下节的原生进程联验。

首次设备登录经同源 Auth 宿主代理，Host Key 留在服务进程环境中。服务器确认身份后才显示已连接，退出停止 SDK 并关闭 WSS。静态构建从 `sdk/bindings-wasm/pkg-web` 读取生成包。 [Auth 宿主配置及路由](docs/auth-host-api.md)

当前已按授权完成 WASM 重建。`pkg-web` 使用 `legacy-client,indexeddb,js,client-storage-indexeddb,p2p`，构建时通过 `llvm-ar` 生成 ring 归档，发布前需运行独立导出检查。

## 原生进程联验

当前集成夹具复用本任务 Docker PG/Redis，为每个测试创建隔离数据库，由正式 `mp-migrate` 应用 core/im 迁移，再启动受限 Auth/Dist、独立 WSS 网关、同源宿主和 Vite。测试结束后关闭进程并删除数据库和凭据文件。Docker 验收入口已有 Linux 镜像的两轮空库启动、三账号登录、私聊收发及资源回收记录。最新 Chromium/WebKit Docker 矩阵已通过消息、群聊、附件和通话场景。 [Docker 启动与清理回执](../../../openspec/changes/standalone-web-im/evidence/local-docker-acceptance-stack.json)

构建后的 Auth、网关与迁移工具应固定副本，避免共享 target 顶层文件被其他构建覆盖。设置三个二进制路径及本地测试容器的数据库、Redis 环境变量后运行：

```sh
export IM_LOCAL_SERVER_BIN=/absolute/path/to/pinned/mp-server
export IM_LOCAL_GATEWAY_BIN=/absolute/path/to/pinned/mp-im-gateway
export IM_LOCAL_MIGRATE_BIN=/absolute/path/to/pinned/mp-migrate
node --test --test-concurrency=1 web/apps/im/scripts/browser-auth.integration.test.mjs \
  web/apps/im/scripts/browser-wire.integration.test.mjs \
  web/apps/im/scripts/browser-session.integration.test.mjs
```

Auth 特性为 `--no-default-features --features diesel-backend,im,redis-cache`；网关为 `-p mp-im --features gateway-bin --bin mp-im-gateway`；迁移工具为 `-p mp-migrate --features im`。`mp-server seed standalone-web-im` 仅允许 development，需要迁移后的操作员数据库与本地 KMS。首次输出含凭据，应保存到私有目录的 0600 文件。研发边界见 [`development-notes.md`](../../../openspec/changes/standalone-web-im/development-notes.md)。

沿用同一组固定二进制和回环测试容器，分别在 Chromium 和 Playwright WebKit 验证真实私聊及设备撤销。

```sh
MP_BROWSER_ENGINE=chromium node --test web/apps/im/scripts/browser-revocation.integration.test.mjs
MP_BROWSER_ENGINE=webkit node --test web/apps/im/scripts/browser-revocation.integration.test.mjs
```

用例覆盖两个账号的中文双向私聊、真实已读、联系人资料、授权有效期、撤销后清空及复登恢复。WebKit 测试在本次隔离浏览器上下文接受回环网关的自签证书。 [双引擎真实链路回执](../../../openspec/changes/standalone-web-im/evidence/local-web-real-auth-compatibility.json)

同设备跨账号隔离用例沿用真实 Auth 和网关。测试先保留原账号的一条未确认消息，再切换账号并核对历史、草稿和发件箱，最后验证原账号复登后的恢复。浏览器兼容套件另核对已打开附件的 Blob 地址在设备撤销时失效。

```sh
node --test --test-name-pattern=should_leave_another_accounts web/apps/im/scripts/browser-outbox.integration.test.mjs
```

[身份与缓存隔离结项回执](../../../openspec/changes/standalone-web-im/evidence/local-web-identity-scope-acceptance.json)

会话链接用例使用 Docker 验收入口同款静态文件服务器。先构建 Web 静态产物，再沿用本节的 Auth、网关、迁移工具和回环测试容器设置执行：

```sh
pnpm --filter @mp/im-web build
node --test web/apps/im/scripts/browser-conversation-link.integration.test.mjs
```

Chromium 和 WebKit 共用这组用例。会话地址可供两名参与者恢复对话，第三账号会被拒绝。窄屏续页用例从独立数据库读取 53 条私聊，其中一名历史联系人已不可访问。网页保留 SDK 的原始分页偏移，续读后可打开旧会话，发送消息并收到真实已读。将 `MP_BROWSER_ENGINE` 设为 `webkit` 即可运行 WebKit。 [私聊续页回执](../../../openspec/changes/standalone-web-im/evidence/local-web-private-dialog-pages-live.json)

会话侧栏按昵称和公开用户名筛选已加载的会话，支持带 `@` 的用户名。同名会话会显示各自的公开用户名，选择结果沿用已存在的会话。使用「搜索用户」还可查询当前应用下的联系账号。 [同名会话验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-sidebar-username.json)

会话列表还在核验其他联系人的资料时，已打开的私聊继续刷新消息并按实际显示位置发送已读。浏览器保留当前草稿。目录稍后恢复时，旧列表结果不会重新显示已确认读完的未读计数。 [私聊刷新回执](../../../openspec/changes/standalone-web-im/evidence/local-web-directory-refresh.json)

### 浏览器真实发送验收

使用包含相应导出的 `pkg-web`，沿用本节 Auth、网关、迁移工具、PostgreSQL 和 Redis 配置。附件用例还需要本地 MinIO。两个命令分别在 Chromium 和 Playwright WebKit 运行，将 `MP_BROWSER_ENGINE` 设为目标引擎。

```sh
pnpm --filter @mp/im-web test:acceptance:browser-reply
pnpm --filter @mp/im-web test:acceptance:browser-attachments
```

回复用例从网页发送原消息和回复，核对完整序号、键盘跳转和已读。附件用例从网页创建普通群，再从文件选择器在私聊和群聊各发送四种附件。收件页用原生播放器播放两类媒体，其中音频校验 150 万字节的范围摘要。收件页也会下载原件并逐个核对字节数和 SHA-256。第三账号尝试打开两个会话地址，数据库和 MinIO 核对八个正式对象。所需 WASM 方法缺失时，命令在启动验收服务前退出并列出方法。当前生成包已通过 Chromium/WebKit Docker 矩阵，WebKit 视频自动播放被浏览器策略阻止时仍记录范围读取与下载结果。 [验收入口回执](../../../openspec/changes/standalone-web-im/evidence/local-web-browser-writes-preflight.json)

真实浏览器验收默认使用 macOS Google Chrome；其他环境可通过 `MP_CHROMIUM_PATH` 指定 Chromium 可执行文件。测试预览服务器只绑定 loopback。

## 附件代理传输验收

发件回执显示附件不可用时，可在原会话选择「重新上传附件」。网页用原文件和附言开启新操作，新的上传发生中断时可继续用「重试附件」，当前输入框内容会保留。明确拒绝权限时可移除该附件。提交结果未知时按原消息标识查询回执。

附件已上传而 SDK 明确确认当前操作未入队时，可以移除附件，或使用原文件引用、消息标识和附言重试提交。若此前有一次结果未知的尝试，仍按原标识核对发件回执。 [未入队恢复回执](../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-submit-not-ready.json)

独立网关配置 `IM_ATTACHMENT_S3_ENDPOINT`、`IM_ATTACHMENT_S3_BUCKET`、`IM_ATTACHMENT_S3_REGION`、`IM_ATTACHMENT_S3_ACCESS_KEY` 和 `IM_ATTACHMENT_S3_SECRET_KEY` 后启用小文件 RPC。部署者预先创建私有且未启用版本控制的桶，并授权网关身份写入、读取和删除对象。生产端点使用 HTTPS，本机夹具使用回环 HTTP。上传的文件上限为 256 KiB，收件方通过文件专用连接读取已提交消息的附件。网关定期回收已过期且未被消息引用的对象。Chromium 和 WebKit 的真实 Docker 矩阵覆盖粘贴、拖入、取消、分片续传、私聊及群聊收发。

已有本地 fixture PostgreSQL、Redis 和私有 MinIO 时，可向现有验收命令提供 `IM_ATTACHMENT_S3_CONTRACT=1` 来运行受限 PostgreSQL 与实际对象存储合同。Node 脚本在已标记且只绑定回环的 MinIO 内创建和回收该次验收的专用桶。

启用此存储的网关也提供四个共享分片方法。独立宿主使用目标会话及文件 SHA-256 初始化，返回 256 KiB 分片计划，代理单文件最大 32 MiB。客户端重连后复用原句柄和回执。原生示例演示续传、确认、提交消息和完整范围下载。 [原生验收示例](../../../sdk/core/examples/group_operations_native.rs)

预签名上传由网关设置 `IM_ATTACHMENT_S3_DIRECT_UPLOAD=true`，Web Auth 宿主设置 `IM_ATTACHMENT_UPLOAD_ORIGIN` 为浏览器可达的对象存储源。桶需允许该 Web 应用源跨域 PUT、暴露 ETag，并对 `im-attachment-staging/` 设置暂存生命周期。启用直传时，应用源码对大于 256 KiB 且不超过 5 MiB 的附件走单对象直传。支持分片的新 SDK 对大于 5 MiB 的附件使用预签名分片。分片失败后，在同一工作区重试会继续使用原句柄，只重传尚未取得 ETag 的分片。移除失败的草稿会取消其暂存上传。确认的文件 ID 再随消息提交。 [预签名上传接口与部署配置](../../../docs/detailed-design/services/mp-im.md) [原生验收示例](../../../sdk/core/examples/group_operations_native.rs)

```sh
IM_ATTACHMENT_S3_CONTRACT=1 node --test web/apps/im/scripts/group-storage.integration.test.mjs
node --test web/apps/im/scripts/native-attachment-transfer.integration.test.mjs
pnpm --filter @mp/im-web test:acceptance:multipart-direct
```

这些命令沿用本地验收的 PostgreSQL、Redis 和固定迁移二进制变量。第一个命令使用以 `mp-im --features gateway-bin` 构建的 `IM_GROUP_CONTRACT_BIN`。后两个使用 `IM_NATIVE_GROUP_PROBE_BIN`，即 `mp-sdk-core --no-default-features --features im,updates` 的 `group_operations_native` 示例，以及可执行的 Auth 与独立网关。分片专项让真实浏览器中断第二片，原生 SDK 更换文件连接后复用首片 ETag，继续上传并核对收件方的整文件 SHA-256。设置 `MP_BROWSER_ENGINE=webkit` 可运行 Playwright WebKit。 [附件存储回执](../../../openspec/changes/standalone-web-im/evidence/local-attachment-storage-acceptance.json) [网页分片验收](../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-direct-multipart.json)

## 交互私聊验收入口

先准备上文的三个固定原生二进制、已初始化角色的专用 PG、Redis 和已有 WASM 包。浏览器夹具先核对工作区与 Docker 数据卷各有 20 GiB 可用空间，再检查本机 Docker 并创建隔离数据库。入口复用现有 WASM，启动 Auth、WSS、身份宿主和 Vite。

```sh
export TEST_DATABASE_URL=postgres://postgres:mp_test_only@127.0.0.1:65405/mp_platform
export MP_TEST_REDIS_URL=redis://127.0.0.1:65407
export MP_TEST_ENV_PG_CONTAINER=standalone-web-im-pg
export MP_TEST_ENV_REDIS_CONTAINER=standalone-web-im-redis
pnpm --filter @mp/im-web start:acceptance
```

PG 和 Redis URL 分别匹配带 `mp.test-env=1` 标签且只发布 `127.0.0.1` 端口的专用容器。前端、Auth、宿主和 WSS 动态分配本机端口，启动回执给出本次 `webOrigin`。WSS 证书的 SPKI 固定仅应用于本轮 Chrome 进程。

启动后打开两个隔离浏览器窗口，预填 Alice/Bob 的随机测试密码，登录后从侧栏复制用户名互搜。三名账号的登录资料保存在回执 `accountsFile` 指向的 0600 临时文件中，字段为 `loginId` 和 `password`。Ctrl+C 关闭窗口和自有进程，移除本次数据库、服务角色、临时凭据及 Redis 前缀。依赖容器继续运行。重新启动将创建新账号环境和空历史。

入口要求工作目录和 Docker 数据卷均至少可用 20 GiB。启动后继续检查两处卷的余量。中途跌破门槛时，中止正在运行的迁移或启动检查，关闭本次已打开的浏览器，并经原清理路径释放本轮账号资料、测试数据库和角色。命令返回 JSON 报告及退出码 1。`pnpm --filter @mp/im-web test:runtime` 验证启动控制、依赖校验和密钥合同。配置相同环境后运行 `pnpm --filter @mp/im-web test:acceptance:entry`，用公开命令连续启动两次，验证三个账号登录、中文收发、已读、重启及退出回收。 [验收证据](../../../openspec/changes/standalone-web-im/evidence/local-private-acceptance-entry.json) [运行期磁盘保护](../../../openspec/changes/standalone-web-im/evidence/local-web-native-browser-storage-runtime.json)

## 交互群聊验收入口

沿用私聊入口的数据库、Redis、Auth 和独立网关配置，指定已编译的 `group_operations_native` 探针。

```sh
export IM_NATIVE_GROUP_PROBE_BIN=/absolute/path/to/pinned/group_operations_native
pnpm --filter @mp/im-web start:acceptance --group
```

命令通过真实 Auth 和 Wire2 创建「原生稳定建群验收」，为 Alice、Bob、Carol 分别打开隔离窗口并预填登录表单。启动回执的 `group` 包含群 ID、群名和原生探针核对的消息序号。Bob 离线后重连应看到「入群期间」「离群间隙」「重新入群后」。Carol 在离群期间访问历史得到 404，重新入群后只看到第一条和最后一条。任选账号登录后可用同一轮环境或新建群验证交互。

网页打开群聊和提交群操作要求生成包包含 `getCurrentBasicGroup`、`createWire2BasicGroup`、`getWire2BasicGroupRoster` 和 `changeWire2BasicGroupMembership`。本地命令复用调用方提供的生成包。`--headless` 适合自动化。Ctrl+C 回收本轮测试账号、数据库、Redis 前缀和本机进程。

```sh
pnpm --filter @mp/im-web test:acceptance:group
```

自动化连续启动两轮，分别验证三账号真实网页登录、原生群历史及每轮资源回收。 [群聊入口验收回执](../../../openspec/changes/standalone-web-im/evidence/local-group-acceptance-entry.json)

## 浏览器消息通知

在已登录页面的侧栏底部选择「开启消息通知」，按浏览器提示授权。开关按当前应用、账号和设备保存。页面在后台且 IM 在线时，过去一分钟内提交的入站消息可触发桌面提示。通知保留通用标题，正文、发件人和附件名称仍在聊天内。点击后，页面按当前账号权限打开对应消息。已撤回或不可见的消息会回到有权访问的会话最新页。定位历史时保留后续消息的未读状态，可以用「返回最新」重新打开最新页。退出、断开连接或关闭开关会清除当前提示。

同一浏览器中，已打开的标签页同步当前应用、账号及设备的通知开关。关闭会收起其他标签页已显示的提示，并使原提示的会话导航失效。配置了 Web Push 的标签页会重新读取当前订阅状态。Worker 在跳转前重新核对订阅版本，延迟显示的旧提醒按原版本关闭。原消息不可见时，转到已授权会话的最新消息并清除地址中的旧定位。 [多标签通知回执](../../../openspec/changes/standalone-web-im/evidence/local-web-notification-tab-preference.json) [通知跳转回执](../../../openspec/changes/standalone-web-im/evidence/local-web-push-late-version.json)

订阅状态查询返回前，如果另一个标签页已开启新订阅，当前标签页保留新的订阅和授权有效期并重新核验。 [订阅状态回执](../../../openspec/changes/standalone-web-im/evidence/local-web-push-status-order.json)

点击「关闭消息通知」时，本机相同账号与设备的已打开标签页立即停用提醒，旧提示失效。后台退订按操作开始时的订阅版本处理，单次请求和回执正文共用 10 秒等待上限。未取得确认时，刷新后可选择「重试关闭后台通知」。旧回执迟到时，浏览器保留已重新开启的订阅。 [关闭通知恢复回执](../../../openspec/changes/standalone-web-im/evidence/local-web-notification-disable-recovery.json)

通知将消息定位交给已打开的聊天窗口时，打开同一地址只保留一条浏览器历史，返回一次即可回到点击前的页面。 [窗口跳转回执](../../../openspec/changes/standalone-web-im/evidence/local-web-push-window-history.json)

页面通知使用标准 `Notification` 接口。配置独立网关 Web Push 后，支持 PushManager 的浏览器可以在关闭聊天页后通过 Service Worker 收到通知。同一浏览器重新登录时，再次点击「开启消息通知」即可把订阅绑定到当前会话。浏览器拒绝权限或当前环境不支持时，页面显示对应状态。 [Notifications API 标准](https://notifications.spec.whatwg.org/) [复登验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-push-reopen.json)

如果浏览器允许页面通知，但明确拒绝 PushManager 订阅，开启通知后会显示「仅在聊天页打开时接收通知」。浏览器会按账号和设备保存此选择，重新登录时可恢复。关闭开关会停用页面提醒。服务或订阅出现临时错误时可重试。 [Push API 订阅合同](https://www.w3.org/TR/push-api/#dom-pushmanager-subscribe) [页面通知回执](../../../openspec/changes/standalone-web-im/evidence/local-web-push-page-fallback.json)

要在本地复验远程退出与通知重试，请使用包含设备管理路由的完整 Auth 和支持 Web Push 的独立网关。按本页的本地环境配置启动服务，在 Chromium 和 Playwright WebKit 各执行一次。用例暂缓第一次 HTTPS 推送响应，在设备退出后返回 503，核对网关终止旧订阅的重试，另一台设备继续收件，目标设备用新会话和新订阅恢复收件。

```sh
node --test --test-name-pattern='should terminate a revoked device push retry' web/apps/im/scripts/browser-push-subscription.integration.test.mjs
MP_BROWSER_ENGINE=webkit node --test --test-name-pattern='should terminate a revoked device push retry' web/apps/im/scripts/browser-push-subscription.integration.test.mjs
```

沿用私聊验收的 Auth、网关、PostgreSQL 和 Redis 配置复验桌面 Chromium。

```sh
pnpm --filter @mp/im-web test:acceptance:notifications
```

先构建静态客户端，再运行通知验收。测试使用 Chromium 自身的权限和通知对象，模拟页面可见性变化，并派发点击事件核对通知定位与退出后的清理。 [通知跳转回执](../../../openspec/changes/standalone-web-im/evidence/local-web-notification-anchor.json)

## 浏览器音视频中继验收

有宿主设备加密和所需 SDK 导出时，私聊顶栏支持选择联系人设备并发起语音或视频通话。来电可接听、视频接听或拒接，浏览器只在发起或接听时请求媒体权限。当前静态验收版使用生成 WASM，生产部署仍需提供设备加密、公钥目录和信令配置。 [聊天页接入](docs/relay-call-media.md)

`BrowserRelayMedia` 管理一条 WebRTC 连接。启用 `p2p` 的 WASM 绑定源码提供实例级 `MessagingClient.getWire2TurnGrant()`，通过已认证的 Wire2 连接调用 `p2p.callGetIceServers`，返回 TURN 地址、用户名、凭据和毫秒级过期时间。调用方应在开始通话时获取并在内存中使用这份配置。过期时间约束客户端使用窗口，Coturn 凭据本身由部署方管理。

发起端用 `createOffer(stream)` 生成 offer，接听端用 `acceptOffer(sdp, stream?)` 生成 answer，发起端用 `applyAnswer(sdp)` 提交 answer。双方通过 `onCandidate` 发出中继候选，通过 `addRemoteCandidate` 接收候选。远端音视频轨道由 `onTrack` 交给调用方。调用 `createOffer` 或 `acceptOffer` 时移交所提供的本地轨道。`close()` 释放连接以及已移交的轨道，包括仍在等待协商的轨道。挂断后才交付的媒体流会立即停止。 [WebRTC 规范](https://www.w3.org/TR/webrtc/)

安装 Coturn 及测试浏览器后，在仓库根目录运行。默认使用 PATH 中的 `turnserver`，可通过 `IM_TURN_BIN` 指定可执行文件。

```sh
pnpm --filter @mp/im-web test:acceptance:relay
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:relay
```

[可运行示例](scripts/browser-call-relay.test.mjs) 启动只监听回环的 TURN。它通过受控设备信令测试两个独立聊天页的呼出、接听、双向合成音视频和挂断，分别核对实际中继候选、RTP 接收字节和资源释放。Chromium 另用仿真设备验证早挂断和采集晚到时的轨道释放。真实 Wire2 和实体设备权限继续验收。 [聊天页回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-workspace.json)

同一用例从测试邮箱重投在线收到的应答和 ICE 候选。接收页确认原条目，已处理的精确副本跳过第二次解密和媒体操作。 [信令重投回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-replay.json)

如需验证网关签发的 TURN 配置，先按私聊验收准备回环 PostgreSQL、Redis 和本地 Auth、Gateway、迁移二进制，再构建原生探针并运行验证。

同一个验收入口会测试应答和两条不同 ICE 候选在离线期间入信箱，接收端复连后按原条目分别确认。重发同一份候选密文复用条目。该用例使用固定测试字节核对传输与存储。

```sh
cargo build -p mp-sdk-core --no-default-features --features p2p,updates --example wire2_turn_grant_native
IM_NATIVE_TURN_PROBE_BIN="$PWD/target/debug/examples/wire2_turn_grant_native" \
  pnpm --filter @mp/im-web test:acceptance:turn-grant
```

探针通过真实 Auth 绑定测试设备，在 WSS 上读取配置并核对凭据。浏览器使用同一配置及网关回执的过期时间申请 Coturn 中继。同一入口另运行原生设备邮箱验收，核对 Auth 证书登记、离线邀约、重投、设备隔离和显式确认。设置 `MP_BROWSER_ENGINE=webkit` 可复跑 WebKit。生成包的新导出已在 Docker Chromium/WebKit 通话矩阵中联验。 [验收入口](scripts/browser-turn-grant.integration.test.mjs) [设备邮箱回执](../../../openspec/changes/standalone-web-im/evidence/local-web-bound-p2p-mailbox.json)

原生公钥目录验收使用新建的回环 PostgreSQL 和 Redis，运行正式迁移器、真实 Auth 和独立 WSS 网关。将 `initdb`、`pg_ctl`、`psql`、`redis-server` 和 `redis-cli` 放到 PATH。可用 `IM_NATIVE_PG_BIN` 指定 PostgreSQL 命令所在目录。Auth 工具用支持 `seed standalone-web-im` 和 `/oauth2/session:logout` 的 `mp-server`。

```sh
cargo build -p mp-migrate --features im
cargo build -p mp-im --features gateway-bin --bin mp-im-gateway
cargo build -p mp-sdk-core --no-default-features --features p2p,updates --example wire2_turn_grant_native
IM_LOCAL_MIGRATE_BIN="$PWD/target/debug/mp-migrate" \
IM_LOCAL_SERVER_BIN=/absolute/path/to/mp-server \
IM_LOCAL_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
IM_NATIVE_TURN_PROBE_BIN="$PWD/target/debug/examples/wire2_turn_grant_native" \
  pnpm --filter @mp/im-web test:acceptance:native-call-directory
```

验收覆盖首次发布、同一证明重放、轮换、精确历史版本、过期续发、另一设备或应用的权限边界、离线信令确认、在线投递与真实 Auth 退出。信令固定使用包含密钥版本的测试字节，验证网关和设备邮箱原样传递。浏览器的 HPKE 验证沿用双引擎用例。 [原生目录回执](../../../openspec/changes/standalone-web-im/evidence/local-web-native-call-directory.json)

生成支持通话的候选 SDK 后，用该 SDK 构建静态包，并选用包含通话目录及迁移 `0160`、`0161` 的运行镜像。安装 Coturn 后，可单独运行正式网页通话用例。用例登录真实账号，选择指定设备，完成在线通话及设备暂离后从邮箱恢复的通话，并测量双端音视频 RTP。浏览器使用测试摄像头和麦克风，正式 Auth、SDK、Wire2 和设备邮箱照常运行。

```sh
pnpm --filter @mp/im-web test:acceptance:docker:calls
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker:calls
```

用例启动前分别核对 9 项 JavaScript 通话方法和 WASM 函数。Compose 通过项目私有挂载读取回环 TURN 凭据。主机浏览器连接回环 TURN，容器中的网关负责签发配置。冻结 SDK 在预检处停止。 [正式通话验收入口](scripts/browser-call-wire2.integration.test.mjs) [当前预检回执](../../../openspec/changes/standalone-web-im/evidence/local-web-browser-wire2-matrix.json)

## 私聊联系人资料

通过用户名或昵称找到用户并打开私聊，点击聊天标题栏头像查看对方的公开昵称和用户名。关闭资料页可继续编辑原草稿。临时读取失败时可重试。

应用代码使用 `PrivateChatService.readSelectedPeerProfile(conversationId)`。传入当前工作区的私聊引用，服务通过实例级 `MessagingClient.getImUserProfile` 重新查询。会话变更或网关返回用户不可用时返回 `null`。 [浏览器示例](scripts/browser-reply-jump.test.mjs) [真实 Auth 与独立网关验证](scripts/browser-dm.integration.test.mjs)

资料页在可见且连接正常时每 30 秒核验一次，在线状态更早到期时提前核验。切到后台暂停核验，回到前台立即重新读取。未知期间隐藏状态，网关确认资料不可用后清除已有昵称和用户名。包含 `presence` 投影的 SDK 可显示本应用的已确认在线状态，现有冻结包支持昵称和用户名。 [公开资料接口](docs/user-discovery-api.md) [前台恢复回执](../../../openspec/changes/standalone-web-im/evidence/local-web-contact-presence-resume.json)

## 账号与当前设备

登录后从侧栏打开「账号与设备」。昵称和用户名来自当前账号的公开资料，授权状态和有效期来自现有 Auth 会话读接口。重新核验发现账号绑定或设备变化时，页面结束本次会话并返回登录。临时读取故障可重试，原凭据只用于同源 Auth 请求。

本设备授权有效时，可查看同一宿主内本账号的其他绑定设备。选择「退出设备」并确认后，目标设备需重新登录。退出失败或结果不确定时页面重查设备列表，任何再次退出都要用当前列表重新确认。 [Auth 设备接口](../../../docs/detailed-design/services/mp-auth.md) [浏览器示例](scripts/browser-reply-jump.test.mjs)

使用包含设备管理接口的本地 Auth、独立网关和 `dist` 产物运行双设备验收。验收会临时暂停目标页的 Auth 轮询，核对网关关闭原连接，其余设备继续收发，并验证复登后旧退出请求返回 409。

```sh
pnpm --filter @mp/im-web test:acceptance:devices
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:devices
```

复用较早的本地 Auth 登录二进制时，可用 `IM_LOCAL_MANAGED_DEVICE_AUTH_BIN` 指定原生示例 `standalone_web_device_authority`。该进程从同一个临时数据库读取授权，只为验收提供设备会话路由。 [原生示例](../../../crates/mp-server/examples/standalone_web_device_authority.rs) [浏览器联验](scripts/browser-revocation.integration.test.mjs) [本地回执](../../../openspec/changes/standalone-web-im/evidence/local-web-managed-device-wire2.json)

验收完整 Auth 进程时，`IM_LOCAL_SERVER_BIN` 指向 `routes --json` 包含 `oauth.session.devices` 和 `oauth.session.devices.logout` 的服务二进制，`IM_LOCAL_MIGRATE_BIN` 需包含该版本所需的迁移，并从环境中清除 `IM_LOCAL_MANAGED_DEVICE_AUTH_BIN`。沿用上面的双引擎命令验证正式服务入口。 [完整 Auth 回执](../../../openspec/changes/standalone-web-im/evidence/local-web-full-auth-managed-devices.json)

退出时网页先关闭工作区。如果未收到撤销确认，页面会向 Auth 核对当前授权。原会话已失效时返回登录，可在同一浏览器切换账号。原会话仍有效或无法核实时，可点击「重试退出」。 [当前设备退出回执](../../../openspec/changes/standalone-web-im/evidence/local-web-logout-recovery.json)

远程退出另一台设备的结果不明确时，页面会重新读取设备列表。读取暂时失败时，点击「刷新设备」可继续核对该设备是否仍在列表或是否已更新登记。如需再次退出，选择当前记录后重新确认。 [远程退出核对回执](../../../openspec/changes/standalone-web-im/evidence/local-web-device-logout-reconcile.json)

远程退出和名单读取各等待最多 10 秒，包含回执正文。退出超时后页面读取名单核对，名单超时后可手动刷新。 [设备请求超时回执](../../../openspec/changes/standalone-web-im/evidence/local-web-device-request-timeout.json)

重新核验当前浏览器时，其他设备名单暂停读取并隐藏。关闭账号与设备面板也会暂停名单读取，已提交的退出保留在当前工作区。重新打开并通过授权核验后，按原目标继续核对；当前设备授权失效后关闭设备管理。 [设备重新核验回执](../../../openspec/changes/standalone-web-im/evidence/local-web-device-recheck-pending.json) [设备面板关闭与重开回执](../../../openspec/changes/standalone-web-im/evidence/local-web-device-dialog-pending.json)

现有用户合同支持检查当前浏览器及退出该设备。其他设备的列表和撤销需要终端用户权限的 Auth 接口。 [Auth 宿主合同](docs/auth-host-api.md#当前设备授权)

## 交互附件验收入口

会话支持附件上传时，可将文件拖入聊天记录或输入区。放下后文件进入该会话的「待发送附件」，点击「发送附件」提交。键盘可继续通过「添加附件」打开文件选择器，也可在输入区粘贴文件。 [浏览器回归用例](scripts/browser-reply-jump.test.mjs)

沿用私聊入口的环境，并指定已经构建的原生附件探针和带 `mp.test-env=1` 标签的回环 MinIO 容器。

```sh
export IM_NATIVE_GROUP_PROBE_BIN=/absolute/path/to/pinned/group_operations_native
export MP_TEST_ENV_MINIO_CONTAINER=standalone-web-im-minio
pnpm --filter @mp/im-web start:acceptance --attachments
```

入口为本轮创建独立 MinIO 桶、数据库和测试账号，先走真实 Auth 和 WSS，在 Alice 与 Bob 的私聊和「附件联验群」各提交图片、视频、音频及普通文件。启动回执的 `attachments.files` 记录项目、类型、字节数和收件方核对的 SHA-256。第三账号的拒绝次数也写在回执中。

启动后在 Bob 的窗口登录并打开 Alice 的私聊可查看四个附件和附言。群附件和第三账号拒绝由原生探针验证。当前生成的 WASM 支持这轮私聊历史回读，新的网页上传、下载和群会话入口随更新后的 WASM 验收。

需要自动化观察时可传入 `--headless`。Ctrl+C 回收本轮 MinIO 桶、账号数据库、服务角色、Redis 前缀和临时登录资料。下面的集成测试会连续运行两轮，核对不同的桶、浏览器私聊历史及每次退出清理：

```sh
pnpm --filter @mp/im-web test:acceptance:attachments
```

[附件入口验收回执](../../../openspec/changes/standalone-web-im/evidence/local-attachment-acceptance-entry.json)

## 附件预览与下载

从消息中的「预览」打开图片或浏览器支持的音视频。对话框显示原始文件名，Esc 或「关闭预览」返回附件按钮。音视频使用原生播放控件。用「下载原文件」可按当前授权另行读取并保存原始字节，继续保留打开的预览。下载失败时可在弹窗内重试，也可取消正在进行的读取。解码失败时，弹窗释放预览资源，仍可下载原件。普通文件和 HTML 通过「下载」保存。当前构建缺少读取能力时，附件卡显示基本信息和限制。返回窄屏会话列表、退出或离开会话时，页面释放预览资源并取消未完成的读取。 [附件原件下载回执](../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-viewer-download.json) [模态对话框键盘交互](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/)

`pnpm --filter @mp/im-web test:browser:compat` 验收受控 SDK 下的点击、键盘与播放行为，可用 `MP_BROWSER_ENGINE=webkit` 选择 WebKit。通过真实网关下载需要包含附件读取导出的生成包。

附件卡和查看器的操作按钮提供对应文件名的可访问描述。读取状态与失败提示也包含文件名，便于在同一聊天中分辨不同附件。 [W3C 可访问描述](https://www.w3.org/WAI/ARIA/apg/practices/names-and-descriptions/#describingtechniques)

WebM 录音与视频的类别由 SDK 和文件网关按容器及轨道确定。纯音频归入音频，包含视频轨道时归入视频。浏览器按解码能力提供预览及原件下载。发布时先更新独立网关，再更新使用新识别逻辑的 SDK。历史对象保留入库时的媒体类型和下载行为。

按上文准备本地附件环境并指定已编译的 `IM_NATIVE_GROUP_PROBE_BIN` 后，可用以下命令核对窄屏复登后的真实收件。使用支持 `downloadWire2Attachment` 的生成包时，用例还逐项比对上传与网页下载的 SHA-256。

```sh
MP_BROWSER_ENGINE=webkit node --test web/apps/im/scripts/browser-received-media.integration.test.mjs
```

## Docker 验收入口

准备本地 Docker、Chromium 和项目 Web 依赖。预先拉取 Compose 文件声明的 PostgreSQL、Redis 与 MinIO 镜像。运行镜像通过以下公开命令构建，前端静态构建复用现有 WASM 包：

```sh
pnpm --filter @mp/im-web build:acceptance:docker
pnpm --filter @mp/im-web start:acceptance:docker
```

启动命令为本轮创建独立 Compose 项目，在空 PostgreSQL 中应用 Core 与 IM 迁移，生成三名测试账号，并配置同源网页、Auth、独立 Wire2 网关和私有 MinIO。网页、WSS 与对象存储发布到本机回环端口。启动时为本轮浏览器固定 WSS 证书。在 CI 使用 `--headless` 可只启动服务并输出回执。

构建和启动均要求本地 Docker socket，检查工作区和 Docker 数据卷各有 20 GiB 可用空间。前端构建结束后、镜像检查结束后及各自下一条 Docker 命令前重新检查。运行期间继续监测。空间跌破下限或无法测量时，构建和启动入口中止本轮命令及其子进程，输出 JSON 失败回执。Compose 启动退出后，验收入口回收本轮容器、卷和临时账号文件。Ctrl+C 也会回收本轮资源。运行镜像准备好后，运行同一验收用例可连续启动两次，检查三账号登录、联系人资料、中文私聊和资源回收。 [Docker 验收进展](../../../openspec/changes/standalone-web-im/evidence/local-docker-acceptance-stack.json) [磁盘检查回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-launch-reserve.json)

若无法检查所选本地镜像，启动入口在分配本轮资源前返回 `runtime_image_unavailable`。回执的 `image` 是本次选择的镜像引用，浏览器验收也保留同一回执。镜像恢复后可沿用 `IM_DOCKER_RUNTIME_IMAGE` 指定它。 [本地镜像预检回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-runtime-image-unavailable.json)

浏览器验收已收到启动回执后，如果进程随后报告低磁盘或无法测量，验收结果会保留失败原因、各卷可用空间和要求的最低余量。报告在本轮 Compose 清理完成后输出。 [运行期失败回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-runtime-disk-report.json)

使用已有本地 PostgreSQL 和 MinIO 验收附件时，临时测试库和桶同样在创建前检查工作区、Docker 镜像和系统临时目录。运行中的原生合同收到低空间结果后停止，并清理本轮数据库与桶。清理后仍可读取资源清单。 [存储夹具预检回执](../../../openspec/changes/standalone-web-im/evidence/local-web-storage-fixture-preflight.json)

```sh
pnpm --filter @mp/im-web test:acceptance:docker
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker
```

两个引擎的 Docker 验收都从空 Compose 环境连续启动两轮。每轮对照 HTTP 提供的 WASM 和静态清单，核对三账号登录、联系人资料、双向中文私聊、真实已读、窄屏复登恢复、第三账号拒绝及资源回收。本机 Safari 验收使用系统 WebDriver，要求 Safari 的开发者设置允许远程自动化。 [干净 Docker 复验](../../../openspec/changes/standalone-web-im/evidence/local-web-frozen-docker-private-history.json) [Apple Safari WebDriver 设置](https://developer.apple.com/documentation/safari-developer-tools/macos-enabling-webdriver)

群聊、附件、会话管理和真实 Wire2 通话会与私聊、浏览器回复、设备管理及 Web Push 一起运行。矩阵默认先跑 Chromium，再跑 Playwright WebKit。每个场景使用独立 Compose 项目，前一轮退出并回收资源后才开始下一轮。任一轮失败时命令返回失败，并标明失败的引擎。复跑单个引擎时显式设置 `MP_BROWSER_ENGINE=chromium` 或 `MP_BROWSER_ENGINE=webkit`。原生 Safari 使用下方的系统浏览器入口。 [双引擎调度回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-dual-matrix-default.json) [通话调度回执](../../../openspec/changes/standalone-web-im/evidence/local-web-browser-wire2-matrix.json)

矩阵两层各检查 39 项 SDK 导出，其中 9 项用于通话。再逐字节核对受检 WASM、浏览器加载的 WASM 和源码归档中的 WASM。归档内的 JavaScript 绑定也须与受检 SDK 一致。静态资产清单覆盖入口、Worker 和服务器可提供的浏览器文件。预检发现缺失导出、资产不符或目录里有清单之外的脚本、样式及 WASM 时停止。群聊核对写入和移除后的历史权限，附件核对两类会话的四种文件、SHA-256、第三账号拒绝及已提交对象数。 [矩阵核验回执](../../../openspec/changes/standalone-web-im/evidence/local-web-browser-multipart-matrix.json)

JavaScript 方法与 WASM 函数分别核验，在同一次启动检查中报告各自缺项。二进制不可读或无法解析时，仍会报告已查到的 JavaScript 缺项。 [双层 SDK 导出回执](../../../openspec/changes/standalone-web-im/evidence/local-web-sdk-export-layers.json)

```sh
pnpm --filter @mp/im-web test:acceptance:docker:matrix
```

可单独运行 `pnpm --filter @mp/im-web test:acceptance:docker:reply` 验收网页私聊回复。它在独立项目中把首条消息的序号设置为 `9007199254741001`，核对浏览器提交、插入位置、引用跳转、已读以及真实数据库中的回复计数。设 `MP_BROWSER_ENGINE=webkit` 可复跑 Playwright WebKit。需要包内的 `queueWire2TextReply` 导出。 [私聊回复 Docker 回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-private-reply.json)

可用以下命令单独复跑会话管理。用例在真实私聊界面执行输入提示、编辑、搜索定位、回应、转发、撤回、置顶和手动未读。核对原消息的全宽序号、收到的内容、复登后的会话状态和受限账号。启动前检查这八项操作所需的 SDK 方法。 [会话管理矩阵回执](../../../openspec/changes/standalone-web-im/evidence/local-web-browser-message-operations.json)

```sh
pnpm --filter @mp/im-web test:acceptance:docker:message-operations
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker:message-operations
```

本机 Safari 与 Chromium 间的私聊验收使用上述三个原生程序、专用 PostgreSQL 和 Redis。在 macOS 的 Safari 开发者设置允许远程自动化后，运行以下命令。用户登录、联系人搜索、中文私聊、双向已读、全宽序号和复登历史均使用实际服务。命令通过系统 `safaridriver` 启动单独的测试窗口，退出时回收它和隔离数据库。

```sh
pnpm --filter @mp/im-web build
pnpm --filter @mp/im-web test:acceptance:safari
```

验收还用同一账号在独立浏览器上下文登记第二台设备。第二台设备退出时模拟丢失已提交的撤销响应，核对旧凭据失效、第一台设备持续收发及同一设备换号后的历史与草稿隔离。 [设备与账号隔离回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-session-isolation.json)

远程退出另一台设备使用单独的验收命令。用不同标签构建当前源码的 Linux 镜像，再用两种浏览器核对目标设备断连、当前设备和另一账号继续收发、目标复登后旧版本请求返回 409，以及本轮资源回收。命令从实际运行的 `mp-server routes --json` 核对设备列表与远程退出路由。没有这两个路由的旧镜像会在登录前报告缺失项。

设备验收用两个独立 Compose 项目分别验证正常回执和回执丢失。第二个项目先让真正的 Auth 提交退出，再丢弃浏览器响应，核对设备名单自动收敛、只提交一次退出以及同一浏览器重新登记。两项也随双引擎矩阵运行。 [设备命令回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-device-receipts.json)

```sh
export IM_DOCKER_RUNTIME_IMAGE=standalone-web-im:devices-auth
pnpm --filter @mp/im-web build:acceptance:docker
pnpm --filter @mp/im-web test:acceptance:docker:devices
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker:devices
```

Debian 软件包镜像不可用时，可用 `IM_DOCKER_RUNTIME_BASE=standalone-web-im:local` 复用同架构的本地验收镜像，再用不同的 `IM_DOCKER_RUNTIME_IMAGE` 标签构建候选镜像。构建检查已安装的系统依赖，使用 Rust 基础镜像内的工具链，从当前源码重新编译并替换 Auth、迁移器和网关。默认运行时基础镜像为 `node:22-bookworm-slim`。

Docker 内访问 Cargo registry 不稳定时，可在宿主机按 `Cargo.lock` 下载 Linux 目标依赖，再把只含 registry `index/` 和 `cache/` 的目录配置为 `IM_DOCKER_CARGO_REGISTRY`。构建只读导入该目录后离线编译，Cargo 继续检查锁定版本及摘要。当前 Apple Silicon 机器的 Docker 目标为 `aarch64-unknown-linux-gnu`。 [Docker 命名构建上下文](https://docs.docker.com/reference/cli/docker/buildx/build/#build-context)

干净 Docker 的 Web Push 验收需要支持 Web Push 的 Linux 网关镜像。命令为本轮启动一个仅容器内可访问的 HTTPS 推送接收服务，核对真实私聊的在线收件、离线加密派发、503 重试和 410 订阅停用。本轮密钥、推送转录和账号文件随 Compose 资源回收。

```sh
export IM_DOCKER_RUNTIME_IMAGE=standalone-web-im:devices-auth
pnpm --filter @mp/im-web test:acceptance:docker:push
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker:push
```

另一个入口使用 Chromium 原生 PushManager 和 FCM，依次验证退订、重新登记、关页后显示无正文通知、复登定位原消息以及第三账号拒绝。需要浏览器和 Docker 中的网关可访问 FCM，测试使用本轮临时账号、订阅和 VAPID 密钥。

```sh
pnpm --filter @mp/im-web test:acceptance:docker:push:chromium
```

测试读取真实 Service Worker 展示的通知，并在浏览器中验证通知地址。系统通知栏点击和原生 Safari 推送由各自的验收环境核对。 [Docker 原生推送回执](../../../openspec/changes/standalone-web-im/evidence/local-web-docker-chromium-fcm.json)

使用本机 Auth 和网关时，原生 FCM 验收还覆盖退订提交后丢失回执、复登后释放原订阅，以及重新开启后关页收件。 [本机 FCM 验收入口](docs/auth-host-api.md#web-push-订阅)

应用包许可证为 GPL-3.0-only。静态产物包含应用许可、第三方声明、预编译 WASM 包随附的许可证和 npm 依赖许可清单，同时提供 `DEPLOYMENT.md`、`CAPABILITIES.md`、`TWEB_SOURCES.md` 与 `SHA256SUMS`。Vite 根据实际打包的 npm 模块生成许可清单，补齐对应上游文本。 [部署说明](docs/static-delivery.md) [能力台账](../../../docs/architecture/standalone-web-im-capabilities.md) [tweb 快照与 SHA-256](third_party/tweb/SOURCES.md) [第三方归属](THIRD_PARTY_NOTICES.md) [Vite 许可清单](https://vite.dev/config/build-options.html#build-license)

`pnpm --filter @mp/im-web test:distribution` 从源码独立构建，核对许可、来源、能力台账与部署文件可从静态入口读取。完整矩阵将 `CAPABILITIES.md`、`TWEB_SOURCES.md` 和 GPL 许可文本与受检源码和交付归档逐字节比对，并检查可运行 HTML、JS、CSS、Worker 和 WASM 中已知的 Telegram 端点及运行配置。浏览器的身份宿主请求始终限制在页面同源范围，跨源重定向在浏览器中被拦截。预编译 WASM 的 Rust 依赖许可随对应 SDK 源码另行审查。 [分发和同源回执](../../../openspec/changes/standalone-web-im/evidence/local-web-tweb-release-boundary.json)

交付静态构建时，随产物提供对应的源码快照或者可访问的源码归档。源码快照包括本应用、移植及归属记录、工作区锁文件、构建脚本和生成该版本 WASM 所用的 SDK 源码及构建配置。记录实际构建提交及所用 WASM 的 SHA-256。当前本地验收使用生成 WASM `da98e6e22dcbe38d7ca9e36a497f4d4e53f512c6359666d9428cb3513e8ada25`，源码归档包含对应的 `sdk/core`、`sdk/bindings-wasm` 和本地协议 crate，并在 `SDK-WASM-SOURCES.md` 说明二进制出处。

## 独立部署与回退

网页使用安全上下文。将静态文件发布到 HTTPS 来源，按下文配置页面路由，并在同一来源挂载 `/api/im-auth/` 和 `/oauth2/im:credentials`。宿主进程读取可信 Auth 来源、App Ref 和宿主签名私钥，独立网关读取服务端签名、数据库及对象存储配置。发布时检查 Web、Auth 与网关指向同一应用和租户。 [身份宿主部署参数](docs/auth-host-api.md) [能力台账](../../../docs/architecture/standalone-web-im-capabilities.md)

发布前保留完整的上一版静态目录、宿主配置版本和 WASM 摘要。需要回退时切换整份静态目录，维持原公开 URL、回环以外环境的 TLS 信任配置、Auth 租户和 IM 持久存储。已提交消息继续由原数据库提供，附件保留通过网关读取的私有桶与正式对象。在目标部署复跑授权与无权账号用例，并核对两个版本各自展示的能力。 [附件配置与验证](#附件代理传输验收)

回退单对象预签名直传时，从同源 Auth 宿主撤下 `IM_ATTACHMENT_UPLOAD_ORIGIN`，确认公开配置省略 `attachmentUploadOrigin`，并让已打开的网页刷新。随后将网关的 `IM_ATTACHMENT_S3_DIRECT_UPLOAD` 设为 `false`，继续使用原附件桶和凭据。网关会继续提供代理上传、代理分片与授权读取。保留原消息引用和正式存储对象，便于核对回退前后的文件字节。 [直传回退验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-direct-upload-rollback.json)

按版本核对打包后的文件和工作区所用 WASM 字节。构建中间产物保留 npm 与 WASM 各自的许可信息。以下命令从仓库根目录运行。

```sh
pnpm --filter @mp/im-web test:distribution
(cd web/apps/im/dist && shasum -a 256 -c SHA256SUMS)
shasum -a 256 sdk/bindings-wasm/pkg-web/mp_sdk_wasm_bg.wasm
```

已有的静态产物可以用来复验同设备的已提交历史。沿用原生进程联验及附件探针配置，测试只清除隔离浏览器中已结算的本地发件箱，保留设备密钥。复登后核对原私聊地址、服务端序号、四类附件卡片、MinIO 对象和实际不可用的入口。

```sh
MP_BROWSER_ENGINE=chromium node --test web/apps/im/scripts/browser-cache-recovery.integration.test.mjs
MP_BROWSER_ENGINE=webkit node --test web/apps/im/scripts/browser-cache-recovery.integration.test.mjs
```

提供加入侧栏搜索前构建的完整静态目录，即可复验旧版、新版及回退。静态专项在同一地址核对实际页面和新版清单，不需要 IM 后端。后续用例在同一 Web 地址、同一组设备和同一 Auth/Wire2 数据上原子切换版本目录，核对两版各自提交的私聊消息和已读。当前版本使用生成 WASM，跨版本切换及真实网页附件字节读取已纳入 Docker 矩阵。 [版本切换验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-sidebar-search-release-switch.json)

```sh
IM_PREVIOUS_WEB_DIST=/absolute/path/to/previous/dist MP_BROWSER_ENGINE=chromium \
  node --test web/apps/im/scripts/browser-release-switch.integration.test.mjs
IM_PREVIOUS_WEB_DIST=/absolute/path/to/previous/dist MP_BROWSER_ENGINE=webkit \
  node --test web/apps/im/scripts/browser-release-switch.integration.test.mjs
```

只验收静态文件和登录页时，在上述 Node 命令中加入 `--test-name-pattern='should load distinct static releases'`。

沿用附件代理传输验收的配置，运行直传开关用例。它在同一应用、数据库和桶上重新启动隔离网关，核对直传授权停止发放、代理及分片继续可用、正式对象摘要一致，以及有无权限的网页账号直达同一私聊地址的结果。

```sh
node --test --test-name-pattern='should preserve committed attachments' \
  web/apps/im/scripts/native-attachment-transfer.integration.test.mjs
```

## tweb 布局与用户搜索

聊天页参考已固定快照的 tweb：360px 侧栏、居中顶栏和浮动输入区，窄屏在列表和会话之间切换。各会话草稿保留在当前账号的内存内，退出后销毁。

打开会话列表中已登记的私聊或普通群后，可以从地址栏复制 `/im/c/conv_…` 链接。打开或刷新链接时，网页先走现有登录和设备绑定，再从当前账号的会话列表解析引用。只有仍有权限的账号能打开历史。窄屏返回列表使用 `/im`，浏览器前进和后退也重新解析链接。退出时清除当前活动链接。 [会话链接回执](../../../openspec/changes/standalone-web-im/evidence/local-web-conversation-links.json)

静态部署需为 `/`、`/login`、`/im`、`/im/` 及 `/im/c/conv_<64 位小写十六进制>` 返回同一 `index.html`。`/im/` 直接提供页面并保留 Worker 作用域。同源 Auth 和静态资源使用各自的路由。Docker 验收静态服务使用同一规则。

使用键盘打开窄屏会话时，焦点先移到当前会话标题。按 Esc 或使用返回按钮，焦点回到会话列表中的原会话。正在输入法组字、回复和弹窗等交互可以先处理自己的按键。窄屏聊天保持连接和未读数的读屏状态区域，异步更新时保留当前输入焦点。未读增加只播报已载入会话的已确认数量，首次读入历史数量和已读下降保持静默。 [可访问性回执](../../../openspec/changes/standalone-web-im/evidence/local-web-chat-accessibility.json) [W3C 焦点顺序](https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html) [W3C 状态消息](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html)

桌面和窄屏聊天的对比度回归覆盖会话选中与未选中状态、未读数、用户名、连接状态、收发时间及输入提示。浏览器按实际前景和背景色核对普通文字达到 4.5:1。 [文字对比回执](../../../openspec/changes/standalone-web-im/evidence/local-web-chat-text-contrast.json) [W3C 文字对比度](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)

点击或用键盘激活「发送」时焦点立即回到输入框。提交到本地发件箱后可以接着输入，收件确认由 SDK 异步处理。发送期间另写的草稿与用户主动移开的焦点会保留。 [连续发送验收](../../../openspec/changes/standalone-web-im/evidence/local-web-compose-send-focus.json)

用键盘发送、重试、取消或移除附件时，焦点回到输入框。上传失败在文件自己的状态区域中同时提供文件名和失败提示，异步结果不移走用户后续选择的焦点。 [附件可访问性回执](../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-upload-accessibility.json)

当前会话用单独的状态区合并新消息计数，聊天记录保留逐条浏览。初始历史、加载较早消息及重复事件不会加入计数。滚动阅读时可接收同样的状态提示，读游标仍按时间线可见性更新。 [当前会话新消息回执](../../../openspec/changes/standalone-web-im/evidence/local-web-current-message-announcement.json)

向上滚动或跳到已加载的旧消息后，可使用「返回最新」回到当前会话末尾。已加载的历史与未发送草稿会保留。从搜索或跨页引用的定位视图返回时，网页会重新读取最新一页。 [返回最新回执](../../../openspec/changes/standalone-web-im/evidence/local-web-return-latest.json)

可在侧栏直接输入用户名或昵称，点击「搜索用户」或完成组字后按 Enter，查看服务器返回的结果。也可通过「新建会话」打开搜索。选择联系人后重新核对其身份。侧栏展示自己的随机 16 位用户名。用户名在终端用户入库时自动分配，部署须应用 Core 0057/0058、IM 0138/0139。 [用户搜索 API](docs/user-discovery-api.md)

使用键盘时，在搜索框按 ↓ 进入首个结果，按 ↑ 进入末个结果。继续按方向键可浏览结果，越过首尾后回到输入框。同名用户可按公开的 `@用户名` 区分，按 Enter 打开当前聚焦的联系人。

可以直接把结果里的 `@用户名` 粘到搜索框。用户退出后，仍可用该用户名查找并给对方留言。 [公开用户名搜索回执](../../../openspec/changes/standalone-web-im/evidence/local-web-displayed-username-search.json)

```sh
node --test web/apps/im/scripts/browser-dm.integration.test.mjs
```

该用例使用两个真实浏览器账号，并将用户 ID 提升至 JavaScript 安全整数范围之外，验证用户名互搜、双向文本和真实已读、窄屏返回与草稿恢复。测试环境仍按上文配置，完整 Docker 栈交付另计。

可以单独验收浏览器在真实读事务已提交、旧连接未交付回执时的重放。入口使用已构建的静态包、现有 SDK 和干净本地 Docker 栈。验收对照原连接与替换连接的完整序号、PostgreSQL 已读位置和重放的零 PTS 增量。

```sh
MP_BROWSER_ENGINE=chromium pnpm --filter @mp/im-web test:acceptance:docker:read-reconnect
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:docker:read-reconnect
```

历史首屏为 50 条，聊天记录顶部可加载更早消息。前插保留阅读位置，实时更新刷新已加载范围；切换会话重新打开最新首屏。真实分页用例发送 55 条后加载旧页，再验证第 56 条新消息不会覆盖旧页或移动阅读锚点。

会话头部的搜索入口按正文和附件说明查找当前私聊或普通群。点击结果会按准确的消息序号读取对应历史。如果消息已撤回或已无法读取，当前结果会从列表移除，焦点回到搜索框，可继续查找。打开搜索结果会保留输入草稿和已读位置，可用「返回最新」回到最新消息。使用含 `searchWire2Messages` 的 SDK 包时入口可用。按本页配置本地 Auth、网关和数据库，并指定 `IM_NATIVE_GROUP_PROBE_BIN` 指向编译好的 `group_operations_native`，可运行 `pnpm --filter @mp/im-web test:acceptance:search` 验证原生 SDK 到真实网关的权限和分页。

会话头部可手动标记未读或清除标记。列表分别显示标记和消息未读条数。网页提交需要包含 `setWire2DialogUnread` 的 SDK 包。沿用同一套本地配置，可运行 `pnpm --filter @mp/im-web test:acceptance:unread` 验证同账号跨设备的提交、复登回读和普通群资格。

已提交的消息可从转发弹窗选择目标会话，并选择隐藏原作者或移除附件说明。网页提交需要包含 `queueWire2Forward` 的 SDK 包，网关数据库需要应用 IM 0151。沿用本地 Auth、WSS 和带隔离桶的 MinIO 配置，可运行 `pnpm --filter @mp/im-web test:acceptance:forward` 验证来源授权、重试、附件下载和冻结浏览器收件。

自己的已提交文本可用消息下方的「编辑」修改。Enter 保存，Shift+Enter 换行，Esc 取消。编辑保持当前草稿、回复和已选附件。编辑失败后可从原消息恢复修改内容。网页写入需要包含 `queueWire2TextEdit` 的 WASM，网关数据库需要应用 IM 0152。沿用本地 Auth、网关和数据库设置，指定编译好的 `group_operations_native`，然后运行 `pnpm --filter @mp/im-web test:acceptance:text-edit`，验证权限、原生离线重放和浏览器历史回读。

自己的已提交消息可用下方的「撤回」打开确认框。保存到发件箱后原消息仍显示，收到权威历史投影后显示「消息已撤回」。撤回使用 `queueWire2Retract`，需要新版 WASM 和网关 IM 0153 迁移。使用同一套本地 Auth、数据库和 MinIO 凭据，可运行 `pnpm --filter @mp/im-web test:acceptance:retraction` 验证原生离线恢复、授权、回执、历史、差量及附件访问。

在可见的已提交消息下选择表情可添加回应，按已选计数可移除。支持按键打开、选择和 Escape 返回。计数以服务端历史为准。接入需要包含 `queueWire2Reaction` 的 WASM 及网关 IM 0154 迁移。可用 `pnpm --filter @mp/im-web test:browser:compat` 验证受控浏览器入口，使用上文的 `group-storage.integration.test.mjs` 验证实际受限数据库、Wire2 RPC 和账号补差。 [SDK 示例](../../../sdk/bindings-wasm/README.md#添加或移除消息回应)

沿用本地 Auth、Gateway、PostgreSQL、Redis 和原生探针配置，运行 `pnpm --filter @mp/im-web test:acceptance:reactions`。它验证原生发件箱离线重连、两个账号的本地缓存和现有 Chromium 包的历史兼容。 [本地回执](../../../openspec/changes/standalone-web-im/evidence/local-message-reaction.json)

### 新建群聊

包含 `createWire2BasicGroup` 的浏览器 SDK 会显示「新建群聊」。填写群名称，通过用户名或昵称选择最多 199 位初始成员，然后创建。页面刷新后，可用「继续创建群聊」恢复当前设备同账号的待确认操作。若服务端已创建群聊，页面以当前群资料和授权历史为准打开群。旧浏览器包没有该入口。 [SDK 调用示例](../../../sdk/bindings-wasm/README.md#创建普通群)

`node --test web/apps/im/scripts/native-group-operations.integration.test.mjs` 使用本地 Auth、Gateway、PostgreSQL、Redis 和原生探针验证实际三账号及稳定回执。`pnpm --filter @mp/im-web test:browser:compat` 验证浏览器交互。 [验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-creation.json)

### 群成员与权限

包含 `getWire2BasicGroupRoster` 的浏览器 SDK 会在群聊顶部显示「群成员」。名单按页显示角色及公开资料。群主可调整管理员角色，群主及有相应权限的管理员可按用户名或昵称邀请用户，或移除允许管理的成员。操作需要确认，提交后等待服务端名单覆盖回执位置。遇到断线可以重试原操作。 [SDK 调用示例](../../../sdk/bindings-wasm/README.md#查看和管理普通群成员)

群成员面板从打开时开始监听当前群更新。权限变化会重新读取名单，迟到的旧名单不会恢复旧的管理操作。名单临时读取失败后，可在下一次当前群更新时自动恢复。 [群成员更新时序回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-roster-initial-update.json)

如果用户确认前已失去当前操作权限，面板撤销待确认操作并提示重新选择。权限恢复后需重新确认。已提交操作继续按原回执结算。 [群成员确认回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-confirmation-revocation.json)

建群和邀请均可按 ↑、↓ 选择结果，按 Enter 添加或进入邀请确认。同名结果和待操作目标会显示公开用户名。搜索按去首尾空白后的 Unicode 码点数校验，输入法组字期间保持输入。 [群成员搜索回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-contact-search.json)

联系人、建群、邀请和会话内消息搜索会识别输入法的候选 Esc。结束组字后，如果浏览器仍将该按键标记为输入法事件，聊天页保留搜索框里的内容与焦点。普通 Esc 仍按浏览器的搜索框和对话框行为处理。 [搜索输入法回执](../../../openspec/changes/standalone-web-im/evidence/local-web-search-ime-escape.json)

群成员操作进入确认时，键盘焦点先到「取消」。按 Tab 可选择「确认操作」。按 Esc 或选择取消，焦点回到原成员操作或邀请搜索框，群成员面板保持打开。 [群确认键盘回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-confirmation-focus.json)

沿用同一套本地 Auth、Gateway、PostgreSQL、Redis 和原生探针，运行 `node --test web/apps/im/scripts/native-group-membership.integration.test.mjs` 验证共享群成员接口和三个账号的权限。 [本地回执](../../../openspec/changes/standalone-web-im/evidence/local-web-group-roster.json)

用包含群聊和回复导出的生成包，以及相同的回环 Auth、Gateway、PostgreSQL 和 Redis 配置，运行真实网页群聊验收。

```sh
pnpm --filter @mp/im-web test:acceptance:browser-groups
MP_BROWSER_ENGINE=webkit pnpm --filter @mp/im-web test:acceptance:browser-groups
```

用例从空数据库开始，以三个隔离浏览器上下文完成建群、邀请、角色与群资料更新、文本及回复收发、断线后复登、移除和重新入群。它核对重新入群前后的可见顺序以及网关持久化计数。启动前检查当前生成包导出。

持久化队列故障验收：`node --test web/apps/im/scripts/browser-outbox.integration.test.mjs`。第一例在真实服务已经接受消息后丢弃发回发送者的帧，刷新复登后使用原发送 ID 重放，双方历史各一条；第二例阻断 Alice 提交，正常退出并登录 Carol，确认 Carol 只发送自己的消息，切回 Alice 后才恢复 Alice 的队列。切换原生账号必须先退出，刷新页面本身不会解除服务端设备账号绑定。

浏览器断线时当前会话和草稿保持可读。原 WSS 未恢复时，网页通过已登录设备重新取得连接，确认同一作用域并同步后继续会话。真实 Chromium 断开接收端两次，验证同页补收、恢复后的实时推送和同设备刷新。 [私聊重连回执](../../../openspec/changes/standalone-web-im/evidence/local-private-reconnect.json)
