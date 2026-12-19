# 独立 Web IM 任务快照

- 工作目录：`/Users/mac/.codex/worktrees/standalone-web-im/miniApp`。
- 分支：`main`，当前提交以远端 `origin/main` 为准。当前版本尚未部署。
- OpenSpec 主任务 **8/19**。1.1 应用基座、1.3 初始能力台账、1.4 独立 Docker 验收栈、2.1 浏览器身份与设备会话、2.3 私聊恢复及发件箱、2.4 独立私聊验收入口和 4.2 独立附件存储完成。下文记录此前的里程碑和各项剩余验证。
- 用户最新约束：WASM 构建已恢复，后续需要构建时可直接执行无需再次批准。保留 WASM 源码与当前生成包，空间保护仍要求构建前检查。

## 当前 main 迁移与原生验收修复（2026-12-19）

Docker Desktop 已恢复，服务端显示 Docker 29.7.2。新数据库的 107 个 core 和 64 个 im 迁移已完成。修复了两个重复 Diesel 版本前缀，将 OTP 邮件和保留迁移改为 `000060a`、`000061a`，并补充唯一版本合同测试。默认 `im,redis-cache` feature 的 `mp-server` 检查通过。早期旧探针验收为 1/2，错误模型迁移后重建探针并复验为 2/2。完整网页群聊和附件矩阵仍等待冻结 WASM 的缺失导出，新的 WASM 构建继续暂停。 [迁移与设备修复回执](evidence/local-web-main-migration-device-fixes-20261219.json) [原生群资料回执](evidence/local-web-main-native-group-info-20261219.json)

## 当前 main 浏览器回归（2026-12-19）

当前开发服务器修复了预编译 SDK WASM 的精确文件系统白名单。修复前 Chromium 和 Playwright WebKit 各有 3 个 SDK 初始化用例因 403 失败。修复后两个引擎完整兼容套件均通过 **137/137**，没有重建 WASM。 [浏览器回归回执](evidence/local-web-main-browser-compatibility-20261219.json) [BugFix-277](../../../docs/bugfix/BugFix-20261219-web-im-vite-sdk-wasm-allowlist.md)

同一提交的运行时合同 **10/10**、Host 合同 **17/17**、静态构建和分发测试 **4/4** 通过。构建复用冻结 WASM，没有启动新的 WASM 编译。 [main 静态检查回执](evidence/local-web-main-static-checks.json)

当前 `main` 的 SDK 导出审计确认冻结包的 JavaScript 和 WASM 两层仍各缺 **28** 个完整矩阵导出。真实三账号群成员回归因 Docker daemon 不可用在预检阶段结束，未创建容器或数据库。 [SDK 导出审计](evidence/local-web-main-sdk-export-audit-20261219.json)

早期 Docker daemon 回执记录了 backend 进程仍保持旧状态且本轮未创建容器。之后已完成 Docker Desktop 重启并通过 Docker 29.7.2 健康检查。 [Docker daemon 回执](evidence/local-web-docker-daemon-recovery-20261219.json)

SDK Core 的 IM 错误模型已完成源码迁移。`group_operations_native` 原生探针构建通过，SDK 单测 **986/986**，真实三账号群验收 **2/2**，群资料在线确认、断线恢复、幂等和权限边界均通过。该修复没有启动 WASM 构建。 [原生群资料回执](evidence/local-web-main-native-group-info-20261219.json) [BugFix-280](../../../docs/bugfix/BugFix-20261219-im-sdk-error-model.md)

修正 ACK 丢失探针对 `SdkErrorKind::Network` 的错误匹配后，群历史、ACK 丢失恢复、群回复和群角色共享层合同 **4/4** 通过。 [原生共享层回执](evidence/local-web-main-native-group-shared-20261219.json) [BugFix-281](../../../docs/bugfix/BugFix-20261219-im-native-group-ack-probe.md)

原生附件共享层和 Chromium 回环对象存储合同 **4/4** 通过。覆盖存储故障期间文本与已读、分片续传、正式 WSS 传输、对象回收、关闭直传后的历史保留和越权拒绝。 [原生附件回执](evidence/local-web-main-native-attachment-shared-20261219.json)

原生 P2P 呼叫密钥目录合同 **1/1** 通过。覆盖密钥发布与轮换、历史读取、离线信令邮箱、同账号设备隔离、错误设备证明、退出后的序列保护和退役目录拒绝。 [原生呼叫目录回执](evidence/local-web-main-native-call-directory-20261219.json)

Chrome Web Push 合同 **7/7** 通过。覆盖订阅迁移、版本重放、设备隔离、离线加密派发、持久重试、撤销、丢失回执恢复、打开页面通知和关闭页面 Worker 通知。 [Push 回执](evidence/local-web-main-push-subscription-20261219.json)

Web Push 双引擎复验完成。Chromium **7/7**，Playwright WebKit **6/6**，另有 1 项关闭页 PushEvent 观察按浏览器能力跳过。其余订阅迁移、设备隔离、离线派发、撤销、重试和打开页通知均通过。 [双引擎 Push 回执](evidence/local-web-main-push-dual-engine-20261219.json)

静态源码归档补齐冻结 SDK Rust 源码和构建输入。`WEB-IM-SOURCES.tar.gz` 包含 SDK Core 251 个 Rust 文件、WASM 绑定 36 个 Rust 文件、协议与内核本地 crate、Cargo.lock 和 Rust 工具链声明。静态构建与分发合同 **4/4** 通过，仍复用冻结 WASM。 [源码归档回执](evidence/local-web-main-source-archive-20261219.json)

源码归档改动后的前端门禁复验完成。Chromium 和 Playwright WebKit 兼容套件各 **137/137**，预检 **21/21**，分发 **4/4**。 [源码归档双引擎回执](evidence/local-web-main-browser-compatibility-source-archive-20261219.json)

复用冻结 WASM 的真实本地私聊入口在 Google Chrome 中完成两轮。首轮创建三账号，验证按随机 16 位用户名搜索、双向中文文本和真实已读。第二轮以新账号启动并确认空历史。两轮数据库、角色、Redis 前缀、进程和账号文件均已回收，WASM 构建保持暂停。 [私聊入口回执](evidence/local-web-private-acceptance-entry-20261219.json)

Playwright WebKit 通过真实 Auth/Wire2 双向中文私聊和发送端已读回执，按分配用户名查找联系人。该场景使用同一冻结 WASM，测试容器和临时数据库已回收。 [WebKit 私聊回执](evidence/local-web-private-webkit-real-dm-20261219.json)

真实私聊完整套件在 Chromium 和 Playwright WebKit 各通过 **11/11**。两种引擎均使用真实 Auth/Wire2，覆盖用户名搜索、同名联系人区分、中文双向消息、已读、断线恢复、历史分页、草稿、窄屏阅读锚点和资料刷新。 [双引擎私聊回执](evidence/local-web-private-dm-real-dual-engine-20261219.json)

## 当前 main 分支核验（2026-12-19）

当前 `main` 在不重建 WASM 的条件下通过类型检查，Web 单元测试 **326/326**，预检 **21/21**，静态分发 **4/4**。冻结 WASM 仍按用户约束保持暂停，群聊、消息管理和完整附件网页写入继续等待所需导出。 [main 分支回执](evidence/local-web-main-static-checks.json)

## 当前核验（2026-12-14）

邮箱注册和验证码在提交 `a55c2325` 上复验。Chromium 与 Playwright WebKit 各通过 **3/3**，覆盖主动邮件验证码登录、密码连续失败后的验证，以及注册账号的随机 16 位字母数字用户名。两个浏览器均用另一账号按公开用户名搜索，验证离线发送及复登后的真实已读。首次 Chromium 触发 **20 GiB** 磁盘保护，清理空闲 Go 编译缓存后重跑通过，两轮隔离容器均已回收。 [双引擎实测回执](evidence/local-web-smtp-auth-docker-rerun.json)

## 当前进度摘要（2026-12-13）

当前修复版的 Chromium 与 Playwright WebKit 兼容回归各 **137/137**，用例名称一致。核对仍可访问的两个 miniApp 工作树，只发现现用冻结 SDK。候选校验确认 JavaScript 和 WASM 两层各缺完整矩阵所需的 **28/39** 项导出。 [当前候选兼容回执](evidence/local-web-current-candidate-compatibility.json) · [现有 SDK 回执](evidence/local-web-existing-sdk-audit.json)

Chromium 真实复现同设备换号后，旧账号设备会话签发和新账号证书请求落在同一秒，Auth 返回 HTTP 503/1003，诊断阶段为 `recent binding change`。使用现有「重新连接」后，实际 IM 凭据返回 HTTP 200，私聊及已读通过，新账号没有再次提交密码。合并复跑时 Playwright WebKit 未发出第二次等待中的 Auth 请求。独立复跑完整通过断线及私聊验收，首个 IM 凭据请求跨秒返回 HTTP 200。 [宿主断线恢复回执](evidence/local-web-auth-disconnect-recovery.json)

修复 macOS 构建取消时存活探测掩盖原始超时的问题。实际进程组回归注入 EPERM 后，仍返回原始原因，并通过进程表确认本轮命令及其后代退出。预检 **21/21**，Docker 配置 **43/43**，运行继续使用 **20 GiB** 磁盘门槛。 [进程回收回执](evidence/local-web-darwin-process-cancellation.json)

真实 Auth/Wire2 对照验收通过。Chromium 与 Playwright WebKit 均收到首个账号已提交登录的截断回应；旧版同设备换号收到 HTTP 403，修复版收到 HTTP 200，两端进入 Wire2，私聊送达并返回真实已读。原标签保持退出，临时进程与数据库目录已回收。 [登录回执恢复](evidence/local-web-committed-login-recovery.json)

同源宿主直接观察到密码登录页面提前断开且 Auth 随后确认成功时，按短期登记的本次凭据结束绑定。Chromium 和 Playwright WebKit 分别经真实 Auth/Wire2 核对两次 HTTP 409、原凭据 401、后续登录 200 和私聊已读。合并复跑通过 Auth 阶段后，Wire2 凭据接口返回一次 HTTP 503。回环 HTTP 专项 **2/2**，Auth 宿主套件 **17/17**。 [宿主断线恢复回执](evidence/local-web-auth-disconnect-recovery.json)

已推送的 `cf788ffc` 产物保存到本地版本目录。两次从独立归档离线重建，各复用 **156** 个依赖，**20** 个清单文件逐字节一致。归档的 **227** 个受 Git 跟踪文件与该提交逐一匹配，另有 **6** 个文件和预编译 SDK 一致。Chromium 与 Playwright WebKit 兼容回归各 **136/136**。本地发布包采用冻结 WASM，后续 Auth 修复继续单独验收。 [固定版本分发回执](evidence/local-web-pinned-release-cf788ffc.json)

首次密码登录的成功回执中断或缺少有效账号信息时，原浏览器仅在凭据签发时明确未绑定账号的情况下，用原凭据结束本次绑定。撤销暂时无从确认时，原标签显示重试入口并保留设备租约。Chromium 和 Playwright WebKit 受控身份回归各 **14/14**，核对同设备跨标签换号及原凭据重试。该版本的前端单测 **326/326**、Auth 宿主 **15/15**，OpenSpec 严格校验通过。 [登录回执恢复](evidence/local-web-committed-login-recovery.json)

浏览器统一限制同源 Auth 请求及完整正文为 10 秒。首次密码登录正文停住时，超时后释放设备租约，另一个标签可主动登录。Chromium 与 Playwright WebKit 受控身份回归各 **13/13**，前端单测 **318/318**，静态分发 **4/4**。磁盘预检恢复至约 **54.4 GiB**。完整 Docker 矩阵仍在 WASM 导出检查处停止，两层各缺 **28/39 项**。Linux 验收镜像开始恢复，OpenSpec **7/19**。 [登录超时回执](evidence/local-web-initial-auth-timeout.json)

公开连接配置沿用同源 Auth 宿主前缀及 **10 秒**请求时限。配置正文中断后，重试沿用当前设备会话，重新确认 Auth 绑定后才显示聊天。Chromium 与 Playwright WebKit 身份回归各 **12/12**，前端单测 **317/317**、静态分发 **4/4**。真实 Auth 登录复验在约 **9.8 GiB** 的磁盘预检处停止。冻结 WASM 摘要一致，OpenSpec **7/19**。 [连接配置回执](evidence/local-web-public-config-retry.json)

Auth 会话复核收到同源 HTTP 401 后立即确认撤销并取消未完成的正文。Chromium 与 Playwright WebKit 完整身份回归各 **11/11**，验证关闭设备面板、清除聊天并断开原 SDK。Web 单测 **315/315**，静态分发 **4/4**。真实 Auth/Wire2 撤销复验在约 **10.9 GiB** 的磁盘预检处停止，冻结 WASM 摘要一致。OpenSpec **7/19**。 [撤销状态回执](evidence/local-web-auth-inspection-status.json)

当前浏览器退出和原 Auth 会话复核各有 **10 秒**请求时限，覆盖响应正文。Chromium 与 Playwright WebKit 完整身份回归各 **10/10**，复核确认撤销后另一标签页可以登录。Web 单测 **314/314**，静态分发 **4/4**。真实 Auth/Wire2 退出复验在约 **11.9 GiB** 的磁盘预检处停止。静态包复用冻结 WASM，OpenSpec **7/19**。 [退出超时回执](evidence/local-web-current-logout-timeout.json)

Web Push 点击等待原页面确认期间，原标签页若整页离开 IM，Worker 先复查客户端和订阅，再另开 IM。Worker 回归 **12/12**，真实 Chromium Worker 通过合成点击验证账号页保持，Chromium 与 Playwright WebKit 均加载了重新构建的 Worker，静态分发 **4/4**。清理闲置 Go 编译缓存后实测释放约 **1.0 GiB**。磁盘约余 **12.6 GiB**，真实 FCM 复跑未越过磁盘预检。OpenSpec **7/19**。 [通知跳转与磁盘回执](evidence/local-web-push-window-changed.json)

静态服务可原子切换活动版本链接。真实 Chromium 与 Playwright WebKit 在同一地址通过旧版、新版及回退，核对新版 Worker 和全部 **20** 个清单文件。配置与启动 **43/43**，预检 **20/20**，静态分发 **4/4**。完整矩阵固定已校验目录，真实 Auth/Wire2 回退仍在约 **11.9 GiB** 的磁盘预检处停止。冻结 WASM 摘要一致，OpenSpec **7/19**。 [发布目录回执](evidence/local-web-static-release-pointer.json)

预览在原件下载期间解码失败时，键盘焦点保留在「取消读取」。Chromium 与 Playwright WebKit 的附件专项各通过 **5 项**，核对原预览地址释放、取消待处理读取，以及重试下载的原始字节。前端单测 **313/313**、静态分发 **4/4**。真实浏览器附件入口仍缺 **7 项**导出，磁盘预检约余 **16.9 GiB**，OpenSpec **7/19**。 [附件取消回执](evidence/local-web-preview-download-cancel-focus.json)

窄屏消息搜索现在可用 Enter 连续翻查空页并原位重试。最后一页有结果时，键盘焦点从继续按钮移至第一个新匹配。双引擎回归核对请求游标、草稿、精确定位及已读位置。Chromium 与 Playwright WebKit 完整兼容回归各 **131/131**，Web 单测 **313/313**，静态分发 **4/4**。静态包复用原 WASM，完整 Wire2 网页搜索仍待新版 WASM。磁盘预检约余 **19.4 GiB**，OpenSpec **7/19**。 [搜索分页回执](evidence/local-web-message-search-pagination-focus.json)

Docker 验收子进程报告低空间并退出后，已打开的浏览器立即进入回收。真实 Chromium 与 Playwright WebKit 各通过一次受控低空间回归，保留原始 **19 GiB** 采样并确认 Compose 及临时账号文件清理。Docker 配置与启动 **41 项**、预检 **20 项**、静态分发 **4 项**通过。真实私聊重建和推送入口均在约 **19.1 GiB** 的本机环境被 **20 GiB** 门槛拦下。冻结 WASM 摘要一致，OpenSpec **7/19**。 [浏览器回收回执](evidence/local-web-docker-browser-owner-exit.json)

干净 Linux 验收启动时，所选运行镜像无法检查会返回 `runtime_image_unavailable` 和镜像引用。此前的真实 Linux 镜像目前不在本机，真实命令行和浏览器入口均取得同一回执，未创建 Compose 资源。Docker 配置与启动 **40 项**、静态分发 **4 项**通过。原生 Safari 本次在创建 WebDriver 会话时要求开启「允许远程自动化」。Docker 最后预检约余 **20.3 GiB**。新的 WASM 构建仍暂停，OpenSpec **7/19**。 [运行镜像及 Safari 复核回执](evidence/local-web-docker-runtime-image-unavailable.json)

Chromium 原生 FCM **2/2**。复验退订回执丢失、旧订阅释放、关页后收到无正文通知，以及真实 Worker 发出旧版本地址后页面拒绝。当前版本聚焦原消息，重复地址保留历史，第三账号无法打开。Playwright WebKit 的受控推送 **2/2**，覆盖退订恢复和 Web Push 被拒绝时的页内通知。Worker **11 项**、双引擎静态各 **2 项**、分发 **4 项**通过。两轮的临时数据库、角色和 Redis 键均回收。本次使用本机 Auth 和网关，旧 Linux 验收镜像已不在本机。系统通知中心点击和原生 Safari 推送仍待验收。Docker 预检约余 **20.7 GiB**，冻结 WASM 保持原摘要。OpenSpec **7/19**。 [通知版本真实 FCM 回执](evidence/local-web-push-version-native-fcm.json)

Playwright WebKit 补跑真实 WebM 历史联验通过。补齐专用 PostgreSQL 的迁移角色后，原生接收端核对私聊和群聊共 **8 个** SHA-256，第三账号拒绝 **8 次**。浏览器首次打开和复登均读到附件历史。临时数据库、服务角色和 MinIO 桶已回收。现有生成包缺少附件下载导出，真实网页收发仍停在 **7 项**附件相关导出的预检。私聊和群聊收件端现共用图片实际解码、关闭焦点和地址释放的断言，双引擎各通过 **2 项**受控回归，静态分发 **4 项**通过。Docker 最新预检约余 **21.4 GiB**，新 WASM 构建继续暂停，OpenSpec **7/19**。 [图片预览与 WebKit 联验回执](evidence/local-web-received-image-preview.json)

Docker Desktop 镜像探测出现错误或超时时，现在在访问 Docker 前返回存储不可读回执。预检 **20 项**、运行时 **10 项**、静态分发 **4 项**通过。确认没有占用后清理可重建的 Go、Rust debug 和 Gradle 缓存，分次实测释放约 **15.3 GiB**。WebKit 重试前余量已低于 20 GiB，本轮未启动测试容器。最后一次预检约余 **18.8 GiB**。冻结包在 JavaScript 和 WASM 两层各缺完整矩阵要求的 **28/39** 项，WASM 构建继续暂停。OpenSpec **7/19**。 [镜像探测与复验回执](evidence/local-web-docker-image-probe-failure.json)

12 月 6 日 Chromium 使用真实 Auth、Wire2、PostgreSQL 和 MinIO 通过 WebM 历史验收。原生收件端核对私聊和群聊共 8 个摘要，浏览器登录及复登均读到附件历史，当前冻结 SDK 缺少浏览器下载导出。WebKit 因运行中余量低于 20 GiB 中止，两轮资源均回收。 [真实联验回执](evidence/local-web-webm-disk-recovery.json)

## 先前检查点（2026-12-06）

WebM 验收改用带时间戳的 PCM 作为 Chromium 录制输入，播放前用离线解码校验测试音信号。旧样本为 110 字节且解码失败，实验中的新样本解出 17,280 个音频样本。Chromium 本地兼容全套 **130/130**，包含 WebM 音视频播放、原件逐字节下载及预览释放。Playwright WebKit 专项 **2/4**，分段读取和解码失败后的下载通过，两个播放用例超时。独立页面的 WebM 视频播放完成，WebM 和 WAV 音频仍停在 0 秒。Web 单测 **313 项**、静态分发 **4 项**通过。真实 WebM 收发入口在磁盘预检停止，最后一次复查约余 **6.5 GiB**，低于 **20 GiB** 门槛。冻结 WASM 摘要一致，构建继续暂停。OpenSpec **7/19**。 [WebM 录制与播放回执](evidence/local-web-webm-pcm-fixture.json)

订阅更换后，页面拒绝 Worker 迟到的旧通知地址，保留当前文档及浏览器历史。Worker 收到拒绝后停止强制导航。兼容复跑还定位并修复了媒体 Worker 的路径变量引用错误。Web 单测 **313 项**、Worker **11 项**、静态分发 **4 项**通过。Chromium 与 Playwright WebKit 各通过 **2 项**静态测试，使用实际 Worker 交付测试地址。 [通知及媒体 Worker 回执](evidence/local-web-push-version-page.json)

修复后的媒体与先前失败用例，Chromium 通过 **19/20**，剩余录制 WebM 用例超时。Playwright WebKit 通过 **7/13**，已收到 HEAD 200 和分段 GET 206，部分音频播放仍停在 0 秒。独立 WAV 页面复现同样现象，未使用 IM 或 Worker。真实 FCM 和完整 Docker 矩阵仍待验收。核实空闲后清理 Go 缓存实测释放 **1.34 GiB**，随后复查余量约 **5.6 GiB**，低于 **20 GiB** 门槛。新的 WASM 构建继续暂停。OpenSpec **7/19**。 [复跑与空间回执](evidence/local-web-push-version-page.json)

通知点击优先复用已有 IM 标签页。首页和公用登录页只有确认收到消息地址才会被复用。收到过期绑定或旧版本后都按原检查停止。Worker 路由 **9 项**、静态分发 **4 项**通过，Chromium 和 Playwright WebKit 各通过 **2 项**静态包回归。18:33 预检约余 **5.2 GiB**。OpenSpec **7/19**。 [通知窗口回执](evidence/local-web-push-window-scope.json)

群的打开和列表核验按各自的群 ID 结算。旧群失权时，已确认的新群可以打开，仍获准的列表项保留。目标失权或全量失效通知会丢弃旧历史。Web 单测 **313 项**，Chromium 与 Playwright WebKit 各 **6 项**受控群授权专项，静态分发 **4 项**通过。17:58 预检约余 **6.2 GiB**。OpenSpec **7/19**。 [跨群授权回执](evidence/local-web-group-per-group-fence.json)

同设备重连通过身份核验后，聊天和通话订阅立即切换。原端点在原连接单独注销，最多等待 5 秒后释放本地句柄。Web 单测 **309 项**、静态分发 **4 项**通过。Chromium 和 Playwright WebKit 的两轮中继套件均通过，实际音视频走回环 Coturn，通话目录和信令仍由夹具提供。17:52 预检约余 **6.6 GiB**。OpenSpec **7/19**。 [通话重连回执](evidence/local-web-call-retirement-reconnect.json)

在新联系人核验期间旧群失权，网页现在清除旧群历史，并继续打开选中的私聊。迟到的旧群分页及搜索定位仍被丢弃。Chromium 和 Playwright WebKit 各通过 **6 项**受控目录和群授权专项，Web 单测 **307 项**、静态分发 **4 项**通过。17:46 预检约余 **6.2 GiB**。OpenSpec **7/19**。 [联系人选择回执](evidence/local-web-contact-group-loss.json)

媒体预览按文档最初加载的地址选择 Worker。新的 `/im/` 文档只登记精确作用域，根 Worker 属于其他应用时，范围外文档直接使用授权整文件预览。Chromium 和 Playwright WebKit 各通过 **8 项**播放回归，Web 单测 **305 项**、静态分发 **4 项**通过。17:40 预检约余 **6.6 GiB**。OpenSpec **7/19**，真实网页附件联验仍待新版 WASM 与 Docker 空间。 [文档作用域回执](evidence/local-web-media-document-scope.json)

tweb 固定提交的公开归档已与本机目录逐文件比对。14 个参考文件全部匹配，实际交付的两份移植源码及 GPL 文本已核对。移植逻辑 **12 项**和静态分发 **4 项**通过。17:35 预检约余 **7.3 GiB**，真实网页附件收发仍待新版 WASM 与 Docker 余量。OpenSpec **7/19**。 [完整快照回执](evidence/local-web-tweb-snapshot-provenance.json)

独立静态服务现为 `/im/` 直接提供应用入口。Chromium 和 Playwright WebKit 各通过 **2 项**静态包测试，核对深链接、登录页和 Worker 接管。Docker 配置合同 **39 项**，静态分发 **4 项**通过。17:30 预检约余 **8.1 GiB**。OpenSpec **7/19**，真实 Docker 矩阵及新版 WASM 仍待恢复条件。 [静态入口回执](evidence/local-web-im-scope-entry.json)

当前 Chromium 和 Playwright WebKit 完整兼容套件各通过相同的 **126 项**，Auth 宿主 **14 项**通过。当前 Web 源码归档两次离线重建，各有 **20 个文件逐字节一致**。原生 Safari 27.2 在创建测试会话时仍要求允许远程自动化。17:25 磁盘预检约余 **8.8 GiB**，完整 Docker 门槛为 **20 GiB**，新 WASM 构建继续暂停。OpenSpec **7/19**。 [当前发布包复验](evidence/local-web-current-release-recheck.json)

真实附件矩阵现包含私聊与群聊的预签名分片直传。超过 5 MiB 的文件在第二片失败后需要用原会话续传，再由收件端核对 SHA-256。回环探针通过 Chromium 和 Playwright WebKit，预检、Docker 配置、分发共 **62 项通过**。现有包在两层各缺完整矩阵 39 项中的 28 项，真实附件入口在启动服务前停止。17:16 预检约余 **9.6 GiB**。OpenSpec **7/19**。 [分片矩阵回执](evidence/local-web-browser-multipart-matrix.json)

分片直传中断后，重试读取本地文件期间取消会立即按原句柄请求释放暂存分片。迟到的文件字节不会进入 SDK 上传。Web 单测 **305 项**、静态分发 **4 项**通过，Chromium 和 Playwright WebKit 各通过 **6 项**受控附件交互。17:10 复核约余 **10.8 GiB**，真实网页取消仍待新版 WASM 和 Docker 余量。OpenSpec **7/19**。 [分片重试取消回执](evidence/local-web-attachment-multipart-preparation.json)

不同群的成员资格交错时，按各自的会话处理授权结果。当前群失权后清除旧历史、取消正在上传的附件，仍获准的群成员名单正常加载。重新入群保留新会话。Web 单测 **304 项通过**，Chromium 和 Playwright WebKit 各通过 **6 项**受控 SDK 专项，静态分发 **4 项通过**。13:46 实测约余 **11.8 GiB**，真实群聊和附件仍待新 WASM 与 Docker 余量。OpenSpec **7/19**。 [群成员资格回执](evidence/local-web-group-membership-race.json)

候选包与完整 Docker 矩阵会在双层导出检查后实际初始化同一份已检 WASM，挡住方法名齐全但缺少 JavaScript 导入函数的组合。现有冻结包 11 项私聊入口通过本地初始化，Chromium 和 Playwright WebKit 各通过 SDK 回归 **5 项**。预检及配置 **57 项**、静态分发 **4 项**、Web 单测 **301 项**通过。13:36 实测约余 **10.5 GiB**，完整矩阵继续等待空间和新版 SDK。OpenSpec **7/19**。 [SDK 初始化预检回执](evidence/local-web-sdk-link-preflight.json)

私聊已读重连已接入真实 Docker Chromium/WebKit 矩阵及独立入口，准备核对 PostgreSQL 游标、同设备重放、零 PTS 增量、发送端已读与草稿。两引擎的真实尝试均在磁盘预检停止，现在会保留当次完整读数。预检、SDK 与 Docker 配置 **56 项**、静态分发 **4 项**通过。13:29 余量约 **13.4 GiB**，完整 Docker 验收门槛 **20 GiB**。OpenSpec **7/19**。 [Docker 重连已读回执](evidence/local-web-docker-read-reconnect.json)

私聊重连时，未确认的已读在同账号和设备的新连接续交相同序号，旧回执失败不会干扰当前结果。Web 单测 **301 项**、静态分发 **4 项**通过，Chromium 和 Playwright WebKit 各通过受控 SDK **3 项**专项测试。确认空闲后清理 Go 编译缓存及已有最终链接产物的 Rust 临时对象，分次实测释放约 **10.3 GiB**。13:22 的 Docker 预检约余 **14.4 GiB**，低于 **20 GiB** 门槛。OpenSpec **7/19**。 [重连已读及清理回执](evidence/local-web-reconnect-read.json)

私聊自动已读现在绑定到当前渲染的时间线。旧视图事件不会提交刚更新且尚未渲染的消息序号。Web 单测 **300 项通过**，Chromium 和 Playwright WebKit 各通过受控 SDK **4 项**专项测试，静态分发 **4 项通过**。13:14 的 Docker 预检约余 **7.5 GiB**，真实 Auth/Wire2 复跑仍待空间满足门槛。OpenSpec **7/19**。 [渲染后已读回执](evidence/local-web-rendered-read.json)

能力台账已随静态包和源码归档交付，记录频道与论坛退役、普通群及各项浏览器能力的验收状态。发布预检比对三处台账，拒绝重新计算摘要后仍与受检源码不同的副本。分发与预检 **59 项通过**。从源码归档使用预填充缓存离线重建，清单内 **20 个文件逐字节一致**。Chromium 和 Playwright WebKit 各通过重建包 **2 项**页面及 Worker 测试。13:07 复查磁盘约余 **7.9 GiB**，完整 Docker 验收门槛 **20 GiB**。OpenSpec **7/19**。 [台账分发回执](evidence/local-web-capability-delivery.json)

同批附件混选时，输入区按文件名提示空文件或超过 32 MiB 的文件，合规文件继续排队，草稿保留。Chromium 和 Playwright WebKit 各通过 **124 项**兼容测试，Web 单测 **299 项**、静态分发 **4 项**通过。现查的 **25 份**不同 SDK 包均未通过完整矩阵的导出预检。12:57 的 Docker 预检约余 **7.7 GiB**，门槛为 **20 GiB**。OpenSpec 保持 **7/19**。 [附件选择回执](evidence/local-web-attachment-selection-feedback.json)

联系人资料的最新已核验昵称会同步到会话列表和筛选。回归覆盖迟到的旧资料、列表请求交错、同一会话草稿及焦点。Chromium 和 Playwright WebKit 各通过 **3 项**受控 SDK 专项测试，Web 单测 **299 项通过**，静态构建复用同一 WASM。12:45 的 Docker 预检约余 **6.6 GiB**，低于 **20 GiB** 门槛。OpenSpec 保持 **7/19**，完整矩阵待新版 SDK 和磁盘余量。 [昵称同步回执](evidence/local-web-contact-nickname-sync.json)

候选 SDK 与完整 Docker 矩阵共用 **38 个方法**的 JavaScript 和 WASM 双层导出检查。新增的平台连接、身份、联系人与基础消息方法在当前冻结包中均存在。冻结包两层仍各缺 **27 项**完整矩阵所需导出。预检及静态分发回归 **58 项通过**，当前候选依赖在锁定条件下完成离线解析。已清理空闲 Rust 增量缓存，实测释放 **2.94 GiB**。12:36 的 Docker 预检约余 **7.7 GiB**。 [基础导出回执](evidence/local-web-sdk-bootstrap-preflight.json)

附件范围读取收到网关 503 后，按原字节区间重试一次。真实 Chromium 和 Playwright WebKit 使用受控 SDK 验证恢复后的精确字节、原播放地址、持续失败的尝试上限，以及关闭预览后取消重试。完整兼容测试各 **122 项通过**。12:26 真实 Docker 预检约余 **7.8 GiB**。 [区间读重试回执](evidence/local-web-attachment-media-range-retry.json)

从 `/im/` 下直接打开会话时，其他应用的根 Worker 已登记，IM 仍可在空闲作用域按区间播放。若精确作用域已有其他应用的登记，播放器直接按当前权限读取整文件。Chromium 与 Playwright WebKit 各通过 **121 项**兼容测试，另有 **298 项** Web 单测。首次 Chromium 并行运行有一项引用消息键盘跳转超时，单独及全套串行复验均通过。当前真实 Docker 预检约余 **9.8 GiB**。 [Worker 作用域回执](evidence/local-web-attachment-media-scoped-worker.json)

本机 MinIO 和原生 PostgreSQL 夹具现在都在访问 Docker 前执行磁盘预检，并在创建测试资源前复测。受控回归验证运行期的原生合同会中止，并清理本轮数据库。预检、SDK 契约、Docker 配置与静态分发共 **57 项通过**。本轮清理空闲 Go 与 Rust 测试依赖缓存时分次实测释放 **3.11 GiB**，12:02 预检约余 **11.5 GiB**。真实存储入口返回了低空间回执。 [存储夹具预检](evidence/local-web-storage-fixture-preflight.json)

WebM 已补齐跨版本上传回执。普通上传、代理分片、预签名直传和预签名分片均有原生回归。回执省略 MIME 或保留通用 MIME 时按普通文件发送。确认类型与原始字节一致时使用内嵌音视频。原生 SDK **970 项通过**，文件协议 **4 项合同通过**。真实 PostgreSQL 和 MinIO 的 Rust 用例通过了旧 MIME、同 ID 重放和重新验证断言。外层对象清单发现本次新增的临时对象未被回收。已补上回收断言并通过编译，修正后的合同和浏览器联验仍待复跑。 [WebM 上传回执](evidence/local-web-webm-upload-receipts.json)

11:52 复查 Docker 卷余量约 **17.5 GiB**。主工作树和本工作树的现有 WASM 候选分别在 JavaScript 与二进制两层缺少 29、27 项导出，均未达到完整浏览器矩阵要求。新的 WASM 构建保持暂停。 [候选检查回执](evidence/local-web-webm-upload-receipts.json)

本轮核实进程占用后清理了已结束验收的 Go 缓存、重新生成的 Rust debug 缓存及 Gradle 派生缓存，分次实测累计释放 **9.83 GiB**。曾恢复到约 **20.9 GiB** 并启动真正的存储联验。结束时预检约余 **17.7 GiB**，低于 **20 GiB**。新增隔离数据库和 MinIO 测试桶均已回收。运行中的 iOS 和 Android 模拟器保留。 [清理与联验记录](evidence/local-web-webm-upload-receipts.json)

OpenSpec **7/19**，其余 12 项继续跟踪。现有私聊版已用真实 Auth 和 Wire2 验证设备绑定、用户名或昵称搜索、中文收发、真实已读、窄屏、刷新和重连。新注册账号自动分配随机 16 位字母数字用户名。 [私聊启动回执](evidence/local-private-acceptance-entry.json) · [用户名搜索回执](evidence/local-web-displayed-username-search.json)

WebM 复验所需的原生迁移工具已从当前 worktree 启用 IM 特性构建，摘要与此前已通过真实联验的迁移器相同。清理空闲缓存累计实测释放 **11.76 GiB**。11:20 复查约余 **19.5 GiB**，磁盘门槛为 **20 GiB**，当前尚无新的真实收发回执。 [验收环境恢复记录](evidence/local-web-webm-runtime-recovery.json)

附件预览、下载和取消读取按钮带有对应文件名的可访问描述，进度与失败提示也包含文件名。Chromium 与 Playwright WebKit 各通过 **119 项**兼容测试，Chromium 另核对实际可访问性树。Web 单测通过 **298 项**。VoiceOver 发声仍待验收。 [附件可访问描述回执](evidence/local-web-attachment-action-accessibility.json)

已修复 WebM 录音和视频被归为普通文件的问题。共享协议用实际录制字节验证了 MIME 类型。Chromium 与 Playwright WebKit 通过受控 SDK 验证播放及下载原件。原生网关和 SDK 已编译，真实 WebM 收件联验因磁盘降至 20 GiB 门槛以下而停止。 [WebM 附件回执](evidence/local-web-webm-attachments.json)

Chromium 已用原生 PushManager 和 FCM 复验退订恢复。原生订阅在复登重试后释放，重新开启并关闭聊天页后，新版本的无正文通知由真实 Worker 展示。原生 Safari 的 WebDriver 创建会话超时，本轮未进入产品用例。 [原生 FCM 恢复回执](evidence/local-web-notification-disable-native-fcm.json)

退订回执丢失后，同一设备复登可重放原版本并释放浏览器订阅。Chromium 和 Playwright WebKit 用真实 Auth、Wire2 与 PostgreSQL 验证提交成功后丢失回执及旧会话重新登记被拒绝。两个引擎各通过 **117 项**兼容回归，Web 单测通过 **297 项**。系统通知栏和原生 Safari 推送仍待验收。 [真实退订回执](evidence/local-web-notification-disable-relogin.json)

群权限、群消息和私聊及群聊附件已有原生 SDK 或受控浏览器回执。新版 WASM 仍是网页直接回复、群聊、附件完整收发和会话操作的验收依赖。当前候选检查显示，冻结包的 JavaScript 和 WASM 两层各缺 18 项内容导出和 9 项通话导出。 [范围播放回执](evidence/local-web-attachment-range-player.json)

默认入口已接入公钥自动发布和 X25519 轮换。Chromium 和 Playwright WebKit 用受控签名目录验证轮换和旧钥保留。原生 SDK 已通过真实 Wire2 验证签名目录、历史版本、Auth 退出、在线投递和设备邮箱。正式网页通话用例已纳入两个引擎的 Docker 矩阵，现有 SDK 在启动前报告两层各缺 9 项通话导出。 [轮换回执](evidence/local-web-call-key-rotation.json) · [原生目录回执](evidence/local-web-native-call-directory.json) · [通话矩阵回执](evidence/local-web-browser-wire2-matrix.json)

普通输入和编辑框现在各有关联的快捷键说明。消息提交期间说明可读，当前会话的发送状态单独播报。Chromium 与 Playwright WebKit 各通过 **107 项兼容测试**，包含跨会话状态、换行、发送和编辑取消及保存。Chromium 另读取实际浏览器无障碍树。VoiceOver 实际发声和新版 WASM 的真实编辑写入仍待验收。 [输入区回执](evidence/local-web-composer-accessible-instructions.json)

Chromium 和 Playwright WebKit 各通过 105 项兼容测试。桌面及 390px 窄屏的搜索和消息输入均有可见键盘焦点。Chromium 的强制颜色测试复现旧焦点丢失，修复后可见系统轮廓。辅助技术实际发声仍待验收。 [焦点回执](evidence/local-web-keyboard-focus-indicators.json)

tweb 的 14 个参考文件和 GPL 文本已与固定上游提交重新核对。静态分发门禁检查归属记录和源码包，并拒绝包含 Telegram 端点的 Worker。源码包离线重建后，清单和列出的 19 个文件逐字节一致。Chromium 与 Playwright WebKit 每种引擎各通过 5 项 SDK 和 Auth 回归、4 项受控附件交互回归。同源代理可继续使用 307，跨源 307 不会转发登录请求。 [分发和同源回执](evidence/local-web-tweb-release-boundary.json)

系统临时目录纳入 Docker 验收空间保护。临时卷独立测量时要求 1 GiB。启动前只剩 512 MiB 时拒绝访问 Docker，运行期从 2 GiB 降到 512 MiB 时停止并清理本轮 Compose 项目。预检 **15/15**，Docker 配置与运行保护 **35/35**，静态分发 **4/4**。 [临时目录保护回执](evidence/local-web-docker-scratch-storage.json)

窄屏会话分页保持键盘焦点。加载失败时可原地重试，筛选空页可继续，按 Enter 可打开新匹配会话。最终没有匹配项时聚焦列表，主动移到搜索框的焦点保持。Chromium 和 Playwright WebKit 各通过 **109 项兼容测试**。 [分页焦点回执](evidence/local-web-dialog-page-focus.json)

从窄屏列表重新打开同一会话时，先核验当前历史权限，再恢复原消息序号和阅读偏移。列表期间收件保留未读，群访问失效留在列表，切换会话后迟到响应不会重新打开旧会话。Chromium 与 Playwright WebKit 各通过 **112 项兼容测试**。 [历史恢复回执](evidence/local-web-retained-history-resume.json)

软键盘打开后粘贴待发附件，时间线仍跟随最新消息。主动向上翻阅时，移除附件并收起键盘保留旧消息和阅读偏移。340px 可视区内顶栏换行时，发送按钮保持完整。Chromium 与 Playwright WebKit 各通过 **113 项兼容测试**。 [输入区调整回执](evidence/local-web-composer-resize-tail.json)

附件 SDK 源码支持按字节区间授权读取。原生测试只请求文末三字节，越界不发起读取，网页在取消或换连接后丢弃迟到响应。原生 SDK 测试 **966 项**，Web 单测 **291 项**通过。 [附件范围回执](evidence/local-web-attachment-range-sdk.json)

当前私聊与联系人目录已分别刷新。Chromium 和 Playwright WebKit 用三个真实账号复验。等待第三方资料回执期间，当前私聊连续收到两条消息，发送方均取得真实已读。草稿保留，资料返回后会话列表恢复。两种引擎各通过 **117 项**兼容回归。 [私聊刷新回执](evidence/local-web-directory-refresh.json)

关闭消息通知时，相同账号与设备的标签页立即停止提醒。后台退订失败后刷新仍可重试，整段回执限时 10 秒。Chromium 和 Playwright WebKit 各通过 **116 项**兼容测试。原生 Safari 复查仍要求开启远程自动化。 [关闭通知恢复回执](evidence/local-web-notification-disable-recovery.json)

音视频首段保持 256 KiB，后续可把最多四个 Wire2 片段合为一次 SDK 读取。Chromium 和 Playwright WebKit 验证 150 万字节区间由六次调用降至三次，旧页面可继续按 256 KiB 读取。原生 SDK 通过 **967 项**测试。 [批量读取回执](evidence/local-web-attachment-range-batching.json)

原生音视频播放器已接通同源范围读取。Chromium 和 Playwright WebKit 用受控 SDK 验证音视频播放、音频跳转、窗口隔离和关闭取消，两套兼容回归各通过 **115 项**。真实私聊和群聊附件用例增加了播放及字节核对，冻结包在两层导出预检处退出。真实 Auth 和 Wire2 播放仍待新版 WASM。 [范围播放回执](evidence/local-web-attachment-range-player.json)

12 月 6 日 09:53 复查，工作树和 Docker Desktop 磁盘镜像所处的卷约剩 **24.3 GiB**，完整 Docker 验收预检要求 **20 GiB**。完整 Docker 双引擎矩阵、原生 Safari、实际读屏，以及许可证和冻结 WASM 对应源代码核验仍待完成。 [兼容测试回执](evidence/local-web-current-browser-compatibility.json) · [通话矩阵回执](evidence/local-web-browser-wire2-matrix.json)

## 通话信令使用已登记的设备公钥加密（2026-12-06）

网页通话适配器使用 RFC 9180 Auth HPKE，核对通话、设备方向、类型及密钥版本。Chromium 与 Playwright WebKit 通过 RFC 向量及真实 Coturn 的双工作区音视频。测试目录提供已签名公钥，独立客户端的自动发布、续期和轮换仍待联验。新的 WASM 构建继续暂停。OpenSpec **7/19**。 [信令加密回执](evidence/local-web-call-signal-hpke.json)

## SDK 通话公钥目录接入（2026-12-06）

原生 SDK 和 WASM 绑定源码提供通话公钥发布与读取，浏览器宿主在两个导出均可用时取得目录。回归覆盖签名和版本核对、错误设备拒绝、退出及同设备重连丢弃旧回执。冻结包的两层各缺 17 个内容导出和 8 个通话导出。OpenSpec **7/19**，新版 WASM 与生产通话仍待联验。 [SDK 公钥目录回执](evidence/local-web-call-device-key-sdk.json)

## 独立网关的通话公钥目录（2026-12-06）

独立网关装配通话公钥发布和查询。PostgreSQL 独立于在线端点保存签名版本，串行处理首发和轮换，最新版本过期时查询不会返回旧版本。撤销设备后不可写入或读取其历史版本。受限角色与原生网关编译通过。SDK 和真实 Wire2 联验待完成，OpenSpec **7/19**。 [目录回执](evidence/local-web-call-device-key-directory.json)

## 通话公钥与 Auth 设备身份的证明（2026-12-06）

已核验的通话设备可通过原 Ed25519 签名器为本地 X25519 公钥签名，绑定应用、账号、设备、版本和期限。Chromium、Playwright WebKit 与 Rust 使用同一向量核对编码，拒绝跨设备、过期或被修改的证明。Rust 验证限制有效期在 Auth 证书内。可信目录和生产通话仍待联验。OpenSpec **7/19**。 [公钥证明回执](evidence/local-web-call-device-key-proof.json)

## 通话设备密钥的浏览器存储（2026-12-06）

已核验的通话宿主工厂可以按应用、账号和设备读取包装后的 X25519 密钥。Chromium 和 Playwright WebKit 验证跨标签唯一性、跨账号与设备隔离、刷新后协商、注销失效以及篡改拒绝。对端密钥分发、轮换、生产信令和新版 WASM 仍待联验。OpenSpec **7/19**。 [本地存储验收](evidence/local-web-call-device-key-storage.json)

## 通话和聊天的 Auth 入场检查（2026-12-06）

预创建的加密实例与工厂同步核验当前 Auth 绑定。回归覆盖账号绑定变化时拒绝通话，以及通话初始化遇到 Auth 503 后，聊天下一次核验成功仍可提交消息。Playwright WebKit 直接读取持久化 X25519 密钥超时，两个浏览器均通过包装存储的刷新、协商和篡改拒绝验证。OpenSpec **7/19**，生产设备加密与新版 WASM 仍待联验。 [通话 Auth 回执](evidence/local-web-call-authority-bootstrap.json)

## 验证设备邀约后显示来电（2026-12-06）

来电在设备适配器认证密文后显示，接听复用同一份 SDP。失败释放句柄，验证期间收到远端结束也会释放句柄。两种浏览器使用受控设备适配器和真实回环 Coturn 验证损坏密文、正常接听与挂断，以及摄像头失败后改用语音。生产设备密钥分发和新版 WASM 仍待联验。OpenSpec **7/19**。 [邀约验证回执](evidence/local-web-incoming-offer-authentication.json)

## 独立 Web SDK 候选包验收入口（2026-12-06）

候选包可在独立目录中检查群聊、附件、会话管理与通话共 26 个 JavaScript 方法及 WASM 函数。回归覆盖没有安装 `pkg-web`、路径含空格、两层分别缺项、二进制损坏以及成功时文件字节一致。当前冻结包的两层各缺 17 个内容导出和 6 个通话导出。静态源码包已核对候选检查脚本，新 WASM 构建仍暂停。OpenSpec **7/19**。 [候选包回执](evidence/local-web-standalone-sdk-candidate.json)

## 当前工作树的双浏览器媒体中继复验（2026-12-06）

Chromium 和 Playwright WebKit 经本机真实 Coturn 双向收到音视频 RTP，选中中继候选，挂断后清理轨道。另核对明确丢失信令回执和摄像头失败后改用语音。冻结包的 JavaScript 与 WASM 层均缺实例级通话所需的六个导出。显式启用 p2p 的 WASM 依赖图已离线解析，正式设备信令和生产加密仍待联验。OpenSpec **7/19**。 [本轮中继复验](evidence/local-web-current-turn-relay.json)

## 当前版本双浏览器完整兼容复验（2026-12-06）

当前静态包和工作树分别通过 Chromium、Playwright WebKit 全套兼容用例，各 96 项。现有 SDK 的 JavaScript 和 WASM 层仍各缺 17 个完整矩阵导出。原生 Safari 的 WebDriver 实测要求启用远程自动化。真实 Docker 和原生 Safari 仍待完整验收，OpenSpec **7/19**。 [当前双引擎兼容回执](evidence/local-web-current-browser-compatibility.json)

## 冻结 WASM 候选可从隔离 Cargo 缓存重放解析（2026-12-06）

只放候选目标依赖时，Cargo 先缺工作区其他包的索引，补齐索引后仍需解析依赖的归档。现已将 817 个包的索引条目与 76 份额外归档独立封装，全数核对后从空 Cargo 目录配合原依赖包执行锁定离线解析。目标图仍为 220 个注册表坐标和 6 个本地 crate。未执行 WASM 编译，源码对应性和权利确认继续跟踪。OpenSpec **7/19**。 [离线缓存复验回执](evidence/local-web-frozen-offline-cargo-replay.json)

## 附件明确未入队时可重试或移除（2026-12-06）

上传完成后，SDK 明确未入队会显示可重试和移除。重试复用已上传对象、消息 ID 和原附言；存在更早的提交结果未知记录时，继续按原操作查询。Chromium 和 Playwright WebKit 使用受控 SDK 核对一次上传、原附言、移除和独立草稿。OpenSpec **7/19**，真实网页上传仍待新版 WASM。 [未入队恢复回执](evidence/local-web-attachment-submit-not-ready.json)

## 冻结 WASM 候选源码的构建依赖归档（2026-12-06）

重新应用历史候选补丁并核对四个源码文件与 Cargo.lock。Rust 1.96.0 离线解析正常与构建依赖，取得 220 份注册表归档和 6 个本地 crate。51 份额外归档出现在原运行依赖许可证清单以外，涉及过程宏、构建脚本及其依赖。逐件与历史锁文件比对，重复打包同一份本地复验材料并核对解包。未运行 WASM 编译，候选对应源码的二进制比对与 AB-P0-13 仍待确认。OpenSpec **7/19**。 [构建依赖回执](evidence/local-web-frozen-registry-build-inputs.json)

## 联系人资料回到前台立即重新核验（2026-12-06）

联系人资料在后台暂停核验、清除原在线观察。回来后立即读取当前资料；切到后台前的迟到查询不能复写状态。Chromium 与 Playwright WebKit 经受控 SDK 验证从在线更新为离线、后台暂停、草稿保留及原焦点恢复。OpenSpec **7/19**，真实网页在线字段仍待新版 WASM。 [前台恢复回执](evidence/local-web-contact-presence-resume.json)

## 当前源码归档离线重建和双浏览器核验（2026-12-06）

用预填充 pnpm 缓存从当期归档独立解压、离线安装和重建两次。第二轮修改 218 个文件的权限及时间。两次均有 18 个产物与现有静态包逐字节一致。第二轮在 Chromium 与 Playwright WebKit 各通过键盘、窄屏及同源 Worker 定位相关两项用例。完整 Docker 矩阵再次实查时，两层 SDK 仍缺 17 个导出。OpenSpec **7/19**。 [当期离线交付回执](evidence/local-web-offline-delivery-browser.json)

## 浏览器验收保留 Compose 运行期磁盘报告（2026-12-06）

浏览器验收等待已就绪的 Linux 项目退出，读取运行期磁盘失败报告和卷余量，并核对本轮资源回收。受控 CLI 先复现只返回退出码，修复后同一用例取得 19 GiB、20 GiB 门槛和低磁盘原因。上轮 WebKit 正常回执的退出原因仍缺少原始报告，真实复跑继续受磁盘门槛限制。OpenSpec **7/19**。 [运行期失败回执](evidence/local-web-docker-runtime-disk-report.json)

## 清理可重建缓存后完成真实远程退出联验（2026-12-06）

确认空闲后清理 Go 编译缓存，清理 miniApp debug 中已有同哈希最终产物的 Rust 临时链接对象。两个正在运行的模拟器、最终二进制与库、现有 Docker 镜像及 WASM 缓存保留。预检恢复后，Chromium 和 Playwright WebKit 均在干净 Linux Compose 环境验证真实 Auth 提交后回执丢失，确认名单回读、退出仅请求一次、目标断连、其他设备继续收发以及复登后旧版本被拒绝。OpenSpec **7/19**，新的 WASM 构建继续暂停。 [磁盘与真实验收回执](evidence/local-web-device-receipts-after-cleanup.json)

当前静态包的正常回执复跑在 Chromium 通过。Playwright WebKit 完成设备登录后没有取得本轮回执，Compose 运行进程退出码为 1，随后实查磁盘重新低于门槛。四轮本地项目资源均已回收。 [正常回执复跑及磁盘记录](evidence/local-web-device-receipts-after-cleanup.json)

## 搜索弹窗保留输入法候选 Esc（2026-12-06）

联系人、初始群成员、邀请成员和会话消息搜索在输入法候选 Esc 后保留查询与焦点。Chromium 和 Playwright WebKit 用浏览器事件复现组字结束后仍带输入法标记的按键，并验证普通 Esc 从弹窗控件关闭、键盘选中同名用户及消息草稿保留。OpenSpec **7/19**，新的 WASM 构建继续暂停。 [搜索输入法回执](evidence/local-web-search-ime-escape.json)

## Linux Docker 设备验收覆盖远程退出回执丢失（2026-12-06）

设备验收命令和双浏览器矩阵各调度正常回执和 Auth 已提交但浏览器丢失回执两种场景。各自使用隔离的 Compose 项目，分别核对撤销及名单回读。报告包含已完成阶段，核对恢复过程仅发起一次退出。CLI 配置夹具已验证场景选择，真实 Linux 复验仍受 20 GiB 磁盘保护。OpenSpec **7/19**，新的 WASM 构建继续暂停。 [设备命令回执](evidence/local-web-docker-device-receipts.json)

## 群作者资料查询临时失败后恢复（2026-12-06）

下一批群历史到达时重新查找暂时失败的作者。资料恢复后补全同一作者的新旧消息，保留草稿；已成功或明确不可访问的资料不重复读取。Chromium 与 Playwright WebKit 使用受控 SDK 核对恢复及切换会话的旧查询隔离。OpenSpec **7/19**，真正的浏览器群聊继续等待新版 WASM。 [发送者恢复回执](evidence/local-web-group-author-recovery.json)

远程退出丢响应的真实 Auth 复验曾达到启动门槛。Chromium 在运行中因低于 20 GiB 中止，Playwright WebKit 在启动检查被拦截。测试数据库与 Auth 角色已回收，真实场景仍待复验。 [运行记录](evidence/local-web-group-author-recovery.json)

## 通知点击确认送达后保留原页面（2026-12-06）

已有聊天页确认接收通知地址时保留页面，1.5 秒内没有确认时，Worker 复核订阅后在原标签页导航。Chromium 和 Playwright WebKit 验证实际 Worker 和页面之间的确认、重复地址及非法地址。Worker 夹具验证未确认的回退和等待期间订阅失效。系统通知栏点击继续验收。OpenSpec **7/19**，新 WASM 构建仍暂停。 [通知点击送达回执](evidence/local-web-push-click-delivery.json)

## 矩阵同时报告两层 SDK 缺项（2026-12-06）

预检分别核对 JavaScript 方法与 WASM 函数，二进制损坏时也保留已确认的 JavaScript 缺项。真实冻结包两层都缺同样的 17 项，Docker 矩阵在启动服务前中止。受控 CLI 夹具复验两层缺项互不相同的情况。OpenSpec **7/19**，新版 WASM 构建仍暂停。 [双层 SDK 导出回执](evidence/local-web-sdk-export-layers.json)

## 设备退出与名单请求的等待上限（2026-12-06）

远程退出和设备名单读取各用 10 秒浏览器等待上限。Chromium 和 Playwright WebKit 的受控 HTTP 用例复验退出与名单依次超时、手动刷新找回结果以及只发一次退出。单测复验收到响应头后的正文超时。真实 Auth 联验仍低于磁盘启动门槛。OpenSpec **7/19**。 [设备请求超时回执](evidence/local-web-device-request-timeout.json)

## Docker Desktop 磁盘镜像所在卷预检（2026-12-06）

macOS 运行入口优先采样虚拟化进程打开的磁盘镜像所在卷，后续沿用该路径。CLI 夹具复现原先默认卷通过但镜像实际所在卷只剩 1 GiB，修复后在查询 Docker 前拦截。本机实际识别 `Docker.raw`，余量仍低于 20 GiB，因此本轮真实 Auth 验收未启动。OpenSpec **7/19**。 [Docker 镜像卷回执](evidence/local-web-docker-actual-volume.json)

## 关闭账号与设备面板时保留远程退出（2026-12-06）

关闭面板后暂停读名单，已提交的退出仍由当前认证工作区保留。重新打开先核验授权，再核对原设备。Chromium 和 Playwright WebKit 用受控同源 Auth 验证关闭与重开、原请求只发一次，以及响应丢失后核对原目标。真实 Auth 复验仍等待满足 20 GiB 磁盘余量。OpenSpec **7/19**。 [设备面板关闭与重开回执](evidence/local-web-device-dialog-pending.json)

## 重新核验当前设备时保留远程退出状态（2026-12-06）

重新核验期间隐藏并暂停读取其他设备名单，已发出的退出只保留一次。授权恢复后继续核对原目标，确认当前授权失效会关闭设备管理。Chromium 和 Playwright WebKit 经受控同源 Auth 验证核验成功、临时失败、退出响应中断和重新恢复。磁盘预检仍低于 20 GiB，上轮新增的真实 Auth 用例待复验。OpenSpec **7/19**。 [设备重新核验回执](evidence/local-web-device-recheck-pending.json)

## 远程退出后按设备名单核对（2026-12-06）

结果不确定时保留原设备及登记版本，列表失败后手动刷新仍可继续核对。Chromium 和 Playwright WebKit 用受控 Auth HTTP 验证响应中断、首次刷新失败及恢复后目标缺席。组件测试覆盖仍在列表和已重新登记，两种情况均须重新确认退出。本地公开验收纳入真实 Auth 提交后丢弃响应的用例，本轮此用例在启动服务前被 20 GiB 磁盘预检拦截。OpenSpec **7/19**。 [远程退出核对回执](evidence/local-web-device-logout-reconcile.json)

## 群资料失权后从当前字段重新编辑（2026-12-06）

群名单确认收回资料编辑权限后，编辑表单关闭并保留面板键盘焦点。临时读取失败仍保留草稿。Chromium 和 Playwright WebKit 经受控 SDK 验证降级、重新获权、远端改名和已提交保存的回执迟到。保存仍按服务端资料回读，重新打开编辑从当前字段开始。三账号原生复验通过群成员权限和群资料权限两项真实 Auth、Wire2 与 PostgreSQL 合同。OpenSpec **7/19**，真实网页群资料保存等待新版 WASM。 [群资料权限回执](evidence/local-web-group-info-capability.json)

## 群成员确认的键盘焦点（2026-12-06）

邀请、移除和角色操作进入确认时，焦点先到「取消」。Esc 或取消保留群成员面板，焦点回到原行操作或邀请搜索框。Chromium 和 Playwright WebKit 经受控 SDK 核对安全取消、精确邀请和仅提交一次，权限撤回仍关闭旧确认。OpenSpec **7/19**，真实网页群操作等待新版 WASM。 [群确认键盘回执](evidence/local-web-group-confirmation-focus.json)

## 附件读取完成后保留键盘位置（2026-12-06）

如果下载完成时焦点仍在即将消失的「取消读取」上，附件卡片与预览弹窗会把焦点交回原下载按钮。Chromium 和 Playwright WebKit 用受控 SDK 核对原文件名与字节，组件测试覆盖临时错误与重试。两个引擎另用真实 Auth 与 Wire2 核对四类私聊附件和窄屏复登，原生 SDK 在私聊及群聊中核对八个对象摘要。OpenSpec **7/19**，完整网页附件授权读取仍需新版 WASM。 [附件读取焦点回执](evidence/local-web-attachment-settlement-focus.json)

## 中文输入法候选键保持当前会话（2026-12-06）

窄屏聊天现在识别组字结束后仍带输入法标记的 Esc，保留输入焦点和会话。回复表单保留原目标，普通 Esc 沿用已有取消或返回行为。Chromium 和 Playwright WebKit 在干净 Docker 环境通过多行中文发送及真实已读，Chromium 另通过 DevTools 开始并提交组字。回复目标已由受控 SDK 回归。OpenSpec **7/19**，网页回复发送仍依赖新版 WASM。 [聊天输入法回执](evidence/local-web-composer-ime.json)

## 浏览器矩阵启动前核对静态交付文件（2026-12-06）

矩阵用同一份文件列表核对静态服务提供的九份部署、许可和 tweb 来源文件。用公开命令复现混入旧 tweb 记录仍被调度，修复后在调度前中止。真实静态包通过 HTTP 核对九份文件与 `SHA256SUMS` 一致，Rust 许可条目漏列或重复时拒绝验收。离线重建的 18 个文件逐字节一致，Chromium 与 Playwright WebKit 各通过两轮干净 Docker 私聊，四轮资源均已回收。OpenSpec **7/19**，新版 WASM 构建仍暂停。 [交付文件回执](evidence/local-web-distribution-notices.json)

## 在会话侧栏区分同名联系人（2026-12-06）

同名私聊各自显示公开用户名，侧栏支持用带 `@` 的用户名直接筛选已加载会话。真实三账号用例从目录建立两条同名会话，分别校验消息和已读，随后在窄屏按用户名找到原会话并验证复登。OpenSpec **7/19**，网页回复发送仍待新版 WASM。 [同名会话验收回执](evidence/local-web-sidebar-username.json)

## 清理闲置缓存后复验 Docker 私聊（2026-12-06）

确认 Go 编译缓存无占用后清理，可用空间从约 20.7 GiB 升至 25.2 GiB。正在运行的 iOS 模拟器及近期使用的 Android 模拟器均保留。Chromium 和 Playwright WebKit 各在两个干净 Docker 项目中通过三账号登录、双向中文消息、真实已读、窄屏复登和权限隔离，项目资源已回收。原生 Safari 仍需允许远程自动化。OpenSpec **7/19**，新 WASM 构建继续暂停。 [清理和私聊复验回执](evidence/local-web-post-cleanup-20261206.json)

## 完整 WASM 打包失败时保留现有产物（2026-12-06）

五种输出暂存并通过声明、文件和大小检查后才替换，替换中途失败与中断可恢复原有包。隔离打包夹具覆盖原产物、部分已有产物与并发构建。冻结 Web WASM 与 JavaScript 绑定未改变，本轮未运行实际 WASM 编译。OpenSpec **7/19**。 [WASM 打包回执](evidence/local-web-wasm-package-preservation.json)

## 八项会话管理操作纳入真实浏览器验收入口（2026-12-06）

已增加双引擎 Docker 用例，覆盖输入提示、编辑、回应、转发、撤回、搜索、置顶和手动未读，核对三账号视图、全宽序号、复登和数据库状态。复跑实际网关和原生 SDK 合同 10 项，两种浏览器各通过 8 项控件回归。冻结 WASM 拦截会话管理用例，完整矩阵需补齐 17 个导出。OpenSpec **7/19**。 [会话管理矩阵回执](evidence/local-web-browser-message-operations.json)

## 通话加密按已核验的设备会话接入（2026-12-06）

宿主可以从当前 Wire2 作用域为已核验的账号和设备创建独立适配器。作用域只含应用、账号和设备引用，退出时发出取消信号，SDK 缺少通话导出时不调用工厂。宿主无法创建适配器时仍可聊天。OpenSpec **7/19**，生产加密实现与新版 WASM 的真实通信继续验收。 [通话加密宿主回执](evidence/local-web-call-host-cipher.json)

## Chromium 在干净 Docker 环境收到原生 FCM 推送（2026-12-06）

使用现有 Linux 镜像和冻结 WASM，Chromium 通过原生 PushManager 登记、退订并重新开启通知，独立网关经 FCM 唤醒关页后的 Service Worker。通知省略正文，复登按通知地址定位原消息，第三账号无权访问。OpenSpec **7/19**，Safari 原生推送和系统通知栏点击继续验收。 [Docker 原生推送回执](evidence/local-web-docker-chromium-fcm.json)

## Docker 浏览器矩阵默认核对两个引擎（2026-12-06）

公开矩阵命令默认串行验收 Chromium 和 Playwright WebKit。两轮都执行私聊、群聊和附件套件，失败时返回对应引擎。可显式复跑单个引擎。完整矩阵仍等待提供九项导出的新版 WASM，OpenSpec **7/19**。 [双引擎调度回执](evidence/local-web-docker-dual-matrix-default.json)

## 等待预览时可直接切换为下载（2026-12-06）

附件预览正在读取时，可用键盘直接选择「下载」。同一张卡片会取消预览、按当前权限读取并保存原文件，焦点留在下载按钮。浏览器可丢弃在切换后才到达的预览字节。OpenSpec **7/19**，真实网页授权下载仍等待提供读取入口的新版 WASM。 [预览切换下载回执](evidence/local-web-attachment-switch-download.json)

## 摄像头不可用时可在原来电改用语音接听（2026-12-06）

来电应答前媒体采集失败会保留原提示和等待时限。重新接听沿用设备通话句柄、已验证邀约和 ICE。受控设备信令复现摄像头权限被拒，浏览器切换语音后通过本机 TURN 实际收到音频。OpenSpec **7/19**。 [来电采集恢复回执](evidence/local-web-call-capture-retry.json)

## Docker 构建和启动复核磁盘余量（2026-12-06）

前端构建和镜像检查结束后，启动下一条 Docker 命令前重新检查 20 GiB 余量。若构建或 Compose 启动已经运行，则中止本轮命令及其插件，等待退出后回收本轮资源。受控磁盘从 21 GiB 跌到 19 GiB 时，镜像构建被拦截，另一个用例确认启动中的插件先退出、资源后回收。复用既有镜像的真实 Chromium 私聊启动、文本发送及退出通过。OpenSpec **7/19**。 [Docker 启动磁盘回执](evidence/local-web-docker-launch-reserve.json)

## 联系人搜索等待期间保留输入焦点（2026-12-06）

提交目录搜索后，焦点回到搜索框并提示进行中或结果数量。等待时可以编辑并提交其他查询，同一等待中的查询不会重复发送，旧结果无法覆盖新的用户名结果。Chromium 与 Playwright WebKit 使用三个真实 Auth 账号核对两个同名结果、带 `@` 的大写用户名精确查询、键盘选中及真实已读。PostgreSQL 五项用户名合同通过，包括 2 万名既有用户回填。OpenSpec **7/19**。 [联系人搜索状态回执](evidence/local-web-contact-search-status.json)

## 等待附件预览时可继续编辑草稿（2026-12-06）

预览请求进行中离开附件卡片会取消读取，迟到字节不会弹出预览或中断输入。Chromium 与 Playwright WebKit 核对重新预览、关闭后焦点恢复、音视频播放和主动取消。普通下载继续使用原授权读取。两个引擎在真实私聊核对四类附件信息及窄屏复登。原生 SDK 另核对群成员离开和重新加入时的文件权限及 SHA-256，验收库、角色和桶均已回收。OpenSpec **7/19**。 [预览焦点回执](evidence/local-web-attachment-preview-focus.json)

## 键盘跳转保留通知定位与草稿（2026-12-05）

登录页和桌面聊天跳转到列表时，焦点进入列表，原通知定位与浏览器历史保持。桌面及窄屏可从会话标题直接聚焦普通或编辑输入框，保留时间线位置和各自草稿。Chromium 与 Playwright WebKit 各用一个干净 Docker 项目完成真实 Auth 与 Wire2 验收，从登录前保留原地址到登录后聚焦完整序号 `9007199254741101`，在输入框发送文本并由对端确认收件。OpenSpec **7/19**。 [键盘跳转回执](evidence/local-web-keyboard-links.json)

## 按本地日期分隔聊天历史（2026-12-05）

私聊和群聊的时间线以可导航的日期标题分隔本地日历日，气泡仍显示时分。Chromium 与 Playwright WebKit 使用 Asia/Shanghai 时区验证 UTC 同一天但本地跨午夜的消息、撤回占位和历史前插。同一天的旧页合并后只显示一个日期标题，窄屏无横向溢出，并保留此前的阅读位置。原生 Safari 27.2 驱动仍要求允许远程自动化。OpenSpec **7/19**。 [跨日历史回执](evidence/local-web-history-dates.json)

## 分页等待期间保持最新阅读位置（2026-12-05）

加载更早历史时，用户继续滚动会更新阅读锚点。Chromium 与 Playwright WebKit 使用本地真实 Auth、Wire2 和同一静态包，延迟实际 SDK 返回旧页，同时接收新的持久消息。两个引擎前插后都保留 56 条消息，锚点变化 0.25 CSS 像素，键盘返回最新后草稿保留并收到真实已读。冻结 WASM 完整矩阵仍缺九项导出。OpenSpec **7/19**。 [分页验收回执](evidence/local-web-pending-history-anchor.json)

## 群时间线显示发送者（2026-12-05）

普通群按已确认消息的完整作者 ID 查询公开昵称。同名作者显示各自的公开用户名，消息行把发送者关联为可访问描述。资料读失败或仍在等待时，历史照常显示。两个浏览器验证重复作者、不可访问资料和离开重进后迟到的旧昵称。各通过 **76/76** 项兼容回归，Web 单测 **271/271**。当前静态包另通过两个引擎各两轮干净 Docker 私聊，四轮资源均已回收。真实群聊矩阵已加入两名发送者的断言，启动前仍报告冻结包缺少六个群聊导出。OpenSpec **7/19**。 [群消息发送者回执](evidence/local-web-group-message-authors.json)

## 本机浏览器验收运行中的磁盘保护（2026-12-05）

本机浏览器夹具运行后继续检查 20 GiB 门槛。受控读数从 21 GiB 跌到 19 GiB 时，迁移用例验证子进程提前结束并回收测试库。已打开真实 Chromium 的用例验证浏览器、Auth 子进程、本轮角色及临时目录均已回收。公用入口返回结构化磁盘报告。修正上一轮 WASM 函数检查后矩阵测试夹具的二进制，保留原调度断言。Docker 配置 **16/16**、本机运行合同 **10/10**、预检 **11/11**、分发 **4/4**，OpenSpec **7/19**。 [运行期磁盘保护回执](evidence/local-web-native-browser-storage-runtime.json)

## 窄屏群聊工具栏可按空间重排（2026-12-05）

320 CSS 像素下曾有两个群聊操作被裁出。修复后，Chromium 和 Playwright WebKit 在 320、390 和 1280 CSS 像素下看到完整群名和五个操作。窄屏按需换行，桌面维持单行。按键返回最新后焦点回到历史，草稿仍在。用例运行真实浏览器和生产视图，群聊数据由受控 SDK 提供。两种浏览器的兼容套件各 **74/74**，Web 单测 **271/271**，OpenSpec **7/19**。 [工具栏重排回执](evidence/local-web-chat-header-reflow.json)

## 浏览器矩阵核对 WASM 函数和归档字节（2026-12-05）

在当前工作树、其他本机 miniApp 工作树和本任务归档中核对了七份 WASM，共两种独立摘要，均缺少完整矩阵所需的九个导出。启动前的预检已补齐两条校验。JavaScript 方法存在时仍核对 WASM 对应函数。源码归档自行通过摘要时仍比对其中的 WASM 与待验收的二进制。预检 **11/11**、分发 **4/4**，当前静态包与受检 SDK 一致。完整 Docker 矩阵在启动前报告九个缺失项，新 WASM 构建继续暂停，OpenSpec **7/19**。 [二进制预检回执](evidence/local-web-wasm-binary-preflight.json)

## 网关 PostgreSQL 中断后的发件箱恢复（2026-12-05）

Chromium 和 Playwright WebKit 各断开独立网关已建立的 PostgreSQL 连接，并拒绝续接。原会话的确认历史保留同一序号，发件箱留有待确认的新文本，数据库写入为零。恢复连接后自动重试，保留原 UUID 和完整协议随机标识，双方收到同一条消息及真实已读，后续草稿保留。分发检查 **3/3**，OpenSpec **7/19**。 [数据库恢复回执](evidence/local-web-db-outage-recovery.json)

## 附件存储返回 503 时的文本和重试（2026-12-05）

Chromium 与 Playwright WebKit 各在独立测试桶故障期间通过真实 Auth 和 Wire2 双向收发文本，双方取得已读。原生文件 SDK 收到 503 时只留下待校验预留记录。恢复存储后，重试沿用该文件 ID，只提交一条消息，并在收件端与 MinIO 核对 262,144 字节及数据库 SHA-256。接收浏览器同址复登后读回文本和附件卡片。网页实际上传和下载继续等新版 WASM。分发验证 **3/3**，OpenSpec **7/19**。 [存储中断回执](evidence/local-web-attachment-store-outage.json)

## 等待联系人核验时可取消（2026-12-05）

选择用户后，可以在等待网关回包时按 Escape 或点击「取消」。Chromium 与 Playwright WebKit 暂扣实际 Wire2 回包，在取消后交还，验证焦点回到各自入口、保留原筛选和草稿、原私聊及已读仍在。随后再次选择可正常进入目标会话。Web 单测 **271/271**，分发检查 **3/3**。OpenSpec **7/19**，网页直接发送回复仍需带对应导出的 WASM。 [联系人取消回执](evidence/local-web-contact-selection-cancel.json)

## 静态发布包离线重建与同源回退（2026-12-05）

在联系人取消改动之前，从当时的归档独立解压两次并使用完整的离线 pnpm 缓存。其中一轮调整了所有源码文件的权限和时间，两轮都逐字节复现 **18/18** 个发布文件。Chromium 和 Playwright WebKit 经真实 Auth 与 Wire2 完成同源升级和回退，逐项核对该版本清单的 17 个文件，并确认两版各提交的一条消息及真实已读。同一设备复用。回退目标的归档没有清单，测试核对了旧入口字节和两条消息。OpenSpec **7/19**。 [离线重建与回退回执](evidence/local-web-current-source-rebuild-rollback.json)

## 已确认替换连接时重查仍在等待的读取（2026-12-05）

Wire2 换到同账号同设备的已核验连接后，等待中的联系人目录、资料、群身份和历史在新连接上重查一次。两个浏览器的受控回归验证搜索完成后不会显示迟到的旧结果。真实 Auth 与 Wire2 复验了联系人资料更新和失权清理；Chromium 真实断线和刷新恢复六条全宽序号消息，重复为零并收到已读。浏览器认证夹具各 **8/8**，Web 单测 **271/271**，OpenSpec **7/19**。 [读取重连回执](evidence/local-web-replaced-link-reads.json)

## 直接粘贴公开用户名和注册后的离线留言（2026-12-05）

目录可直接查询符合生成格式的 `@用户名`，侧栏与弹窗保留 `@` 和大小写。Chromium 和 Playwright WebKit 经真实 Auth、SMTP、Wire2 各注册一名新用户。另一账号在对方退出后以带 `@` 的大写用户名搜索并提交消息。原设备复登后用户名保持、消息可见，发送方收到已读。数据库合同 **5/5**，搜索兼容回归各 **4/4**，Web 单测 **270/270**，OpenSpec **7/19**。 [公开用户名搜索回执](evidence/local-web-displayed-username-search.json)

## 会话文字的桌面与窄屏对比度（2026-12-05）

会话名称、预览、未读计数、用户名、连接状态、时间和输入提示按计算样式测量。Chromium 与 Playwright WebKit 在桌面和 390px 窄屏检查 13 类文字，最低 **4.83:1**，达到普通文字的 **4.5:1** 阈值。焦点和未读播报回归也通过。原生 Safari 仍需允许远程自动化。OpenSpec **7/19**。 [文字对比回执](evidence/local-web-chat-text-contrast.json) [W3C 文字对比度](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)

## 脱敏操作耗时与当前发布版私聊复验（2026-12-05）

Auth 与 IM 操作使用同一页面范围记录耗时和结果。Chromium 与 Playwright WebKit 验证登录、历史、发送、终态回执、附件读写及主动重连，数据不含凭据、正文或文件名。双浏览器兼容套件各 **71/71**，Web 单测 **264/264**。当前静态包在两个浏览器各通过两轮干净 Docker 私聊，并通过真实会话链接和跨账号隔离复验。四轮容器、网络和卷均已回收。完整矩阵仍缺九项 WASM 导出，OpenSpec **7/19**。 [脱敏诊断回执](evidence/local-web-operation-diagnostics.json)

## 静态会话入口限制浏览器连接来源（2026-12-05）

静态入口和 Worker 现在按实际配置限制同源 Auth、独立 WSS 网关和附件直传连接。Chromium 和 Playwright WebKit 各通过 **4/4** 项 SDK 浏览器回归，包含冻结 WASM 加载、配置的回环 WSS 握手和存储请求，以及非配置端口与内联脚本拦截。实际发布目录的深链接和刷新均可打开登录页。Docker 全功能复验因磁盘低于 **20 GiB** 未启动，OpenSpec **7/19**。 [静态策略验收](evidence/local-web-static-connect-policy.json)

## 迟到的关闭回执保留已重新开启的通知（2026-12-05）

旧关闭回执返回前另一标签页已完成新订阅时，继续保留新版本、有效期和 PushManager 订阅。两个浏览器用共享缓存与浏览器锁验证了旧回执退出及随后关闭当前版本的清理，各通过 **6/6** 项认证夹具回归。真实 Auth 与网关核对订阅关闭、旧版本拒绝和跨账号隔离。Chromium 另通过本地关页推送和原消息定位。Web 单测 **263/263**。本机四份既有 WASM 产物均缺少完整矩阵所需的九项方法，OpenSpec **7/19**。 [关闭通知时序回执](evidence/local-web-push-disable-order.json)

## 迟到的通知状态保留另一标签页的新订阅（2026-12-05）

两个同源标签页使用浏览器共享缓存与锁，复现旧状态请求等待期间登记新订阅。修复后新版本及有效期保留，旧标签页重新核验为开启。Chromium 和 Playwright WebKit 各通过 **5/5** 项浏览器回归和 **3/3** 项本机 Auth、Wire2、HTTPS 推送联验。Chromium 用真实 Worker 与本地推送夹具复验关页收件和复登定位。Web 单测 **262/262**，OpenSpec **7/19**。 [订阅状态回执](evidence/local-web-push-status-order.json)

## 等待附件回执时继续结算其他消息（2026-12-05）

单条附件状态查询长时间未返回时，后续已确认的文本先进入历史。同一操作只保留一次进行中的回执查询，附件到达后按原标识和附言结算。Chromium 和 Playwright WebKit 各通过 **67/67** 项兼容回归，Web 单测 **261/261**。真实网页附件收发仍待新版 WASM，OpenSpec **7/19**。 [附件慢回执验证](evidence/local-web-attachment-slow-receipt.json)

## 附件回执读取失败时继续结算其他消息（2026-12-05）

单条附件状态查询失败时，其他已读回执可继续更新消息。附件保持原提交与附言，后续查询恢复时按原回执显示。Chromium 和 Playwright WebKit 各通过四项定向回归，覆盖文本先显示、附件晚结算、原附言和单次上传提交。Web 单测 **260/260**。真实网页附件收发入口在启动前报告缺少五项 WASM 导出，OpenSpec **7/19**。 [附件回执隔离](evidence/local-web-attachment-receipt-isolation.json)

## 群成员操作确认前失权（2026-12-05）

权威名单显示操作失效时，网页撤销未提交的成员操作确认及失权的邀请搜索，提示后恢复焦点。重新获得权限时必须重新选择和确认，已提交操作仍按原 ID 与名单版本结算。三账号原生探针在真实 Auth、Wire2 和 PostgreSQL 验证角色传播、成员移除、重放及重入后的历史范围。网页真实提交仍需新版 WASM，OpenSpec **7/19**。 [群成员确认回执](evidence/local-web-group-confirmation-revocation.json)

## 群成员面板首次读取期间的角色更新（2026-12-05）

群成员面板在读取名单前开始监听当前群。等待期间收到降级通知时，立即重新核验名单并忽略旧响应。临时读取失败后，下一次群更新也能恢复面板。上述时序已通过 Chromium 和 Playwright WebKit 的实际 UI 与受控 SDK 验证。真实网页群聊命令在启动前报告缺少六项 WASM 导出，OpenSpec **7/19**。 [群成员更新时序回执](evidence/local-web-group-roster-initial-update.json)

## 浏览器矩阵的静态资产完整性（2026-12-05）

浏览器矩阵使用和验收服务器一致的路径规则核对可提供的静态资产。回归先复现页面引用清单之外的旧脚本时仍会调度三个验收文件，修复后在调度前拒绝。当前实际静态包核验通过，Docker 配置与预检回归 **14/14**，Web 单测 **259/259**。冻结 WASM 仍缺九项导出，完整矩阵未启动，OpenSpec **7/19**。 [静态资产核验回执](evidence/local-web-browser-matrix-asset-inventory.json)

## 同名搜索结果打开前失权（2026-12-05）

联系人资料在选中时被网关明确拒绝，弹窗只移除对应账号，保留原查询、其他结果和会话草稿。两个引擎通过真实 Auth 与独立 Wire2 联验，验证失权后可用方向键继续选择另一个同名账号。兼容回归各 **62/62**，Web 单测 **259/259**。清理约 3.8 GiB 的未占用 Go 编译缓存后启动预检通过，验收资源已回收。OpenSpec 主任务 **7/19**，新 WASM 构建继续暂停。 [联系人结果失权回执](evidence/local-web-contact-search-revocation.json)

## 关闭或失权后的附件播放（2026-12-05）

浏览器关闭附件预览或撤回当前读取能力后，播放器主动暂停并释放已加载的媒体。Chromium 回归先复现已移出页面的音频仍在播放。修复后，两个浏览器核对了播放器状态、旧对象 URL 失效和焦点恢复。Chromium 和 Playwright WebKit 兼容回归各 **61/61**，Web 单测 **259/259**。冻结包仍缺少 `downloadWire2Attachment`，真实网页授权下载待新版 WASM；OpenSpec **7/19**。 [播放结束回执](evidence/local-web-attachment-playback-release.json)

## 通话描述回执丢失后的远端结束（2026-12-05）

邀约或应答已发起发送、随后未取得回执时，浏览器停用本地媒体和候选，使用原句柄尝试挂断，同时向调用方报告原发送错误。定向用例覆盖两种描述，先复现零次挂断。Chromium 和 Playwright WebKit 使用真实回环 Coturn 和受控信令复验，均观察到对端先显示来电，再因终态关闭。Web 单测 **259/259**。生产设备加密与新版 WASM 联验仍待完成，OpenSpec **7/19**。 [描述回执丢失验证](evidence/local-web-call-description-receipt.json)

## Chromium 原生关页推送与已有窗口返回（2026-12-05）

Chromium 使用原生 PushManager 重新登记 FCM，关页后由真实 Auth、独立 Wire2 和 FCM 收到无正文通知。已打开的窗口通过实际 Worker 的 `WindowClient.postMessage` 定位原消息，重复路由不会增加历史，可一次返回列表。真实浏览器先复现历史长度从 3 增至 4，修复后本地 HTTPS 和 FCM 两条回归均通过。系统通知栏交互及 Safari 原生验证仍待完成，OpenSpec **7/19**。 [窗口跳转回执](evidence/local-web-push-window-history.json)

## 旧推送版本与撤回消息定位（2026-12-05）

通知订阅换版本后，迟到的旧提醒会收起，旧点击不能继续跳转。通知原消息撤回时，页面回到已授权会话的最新消息，并清除地址中的失效定位。Worker 回归 **5/5**，Web 单测 **257/257**，Chromium 和 Playwright WebKit 兼容回归各 **60/60**。通过真实 Auth、独立 Wire2、本地 HTTPS 加密推送夹具和 Chromium Service Worker 实测关页收件、复登定位与跨账号拒绝。使用现有 WASM，OpenSpec **7/19**。 [通知跳转回执](evidence/local-web-push-late-version.json)

## Docker 矩阵的静态 SDK 核验（2026-12-05）

矩阵预检核对源码归档中的 JavaScript 绑定和当前受检 SDK，并校验静态 WASM、页面、浏览器脚本和通知 Worker。两个定向回归先复现过旧绑定或替换脚本能够进入调度，修复后均在 Docker 启动前拒绝。当前实际静态包核验成功。冻结 WASM 缺九项导出，完整矩阵仍待验收，OpenSpec **7/19**。 [矩阵静态核验](evidence/local-web-browser-matrix-static-sdk.json)

## 多标签页通知开关（2026-12-05）

同一应用、账号和设备的通知偏好在打开页面之间同步。Chromium 和 Playwright WebKit 在各自的两个真实标签页，用受控 SDK 与通知边界验证关闭旧通知、取消点击导航、禁止新提醒以及重新开启。已配置 Web Push 的标签页重新核验状态，受控单测覆盖迟到的旧预备结果和其他设备的存储键。生产推送多标签联验继续待完成。OpenSpec **7/19**。 [多标签通知回执](evidence/local-web-notification-tab-preference.json)

## 原生浏览器验收磁盘预检（2026-12-05）

复用既有 PostgreSQL 和 Redis 的原生浏览器夹具，现已在调用 Docker 和迁移前使用现有 20 GiB 启动检查。低空间回归确认在阈值以下直接退出，Docker 配置及预检用例 **17/17**。清理闲置依赖、调试增量缓存和桌面打包展开目录后，本机 Docker 预检曾通过。末次核对约余 19 GiB，预检再次拦截。仍在运行的两个模拟器保留。完整矩阵继续等待新版 WASM 的九项所需导出，OpenSpec **7/19**。 [原生浏览器预检回执](evidence/local-web-native-browser-storage-preflight.json)

## 联系人资料持续核验（2026-12-05）

资料页打开时继续核验，网关临时缺少在线观测时保持状态未知并允许后续恢复。Chromium 和 Playwright WebKit 使用冻结 WASM 与真实 Auth、Wire2 验证昵称更新、资料失权清除、草稿和焦点恢复。实际网页读取生产在线字段仍需新版 WASM，OpenSpec **7/19**。 [资料刷新回执](evidence/local-web-contact-profile-refresh.json)

## tweb 来源修订与静态包离线重建（2026-12-05）

14 个参考文件均与 tweb 上游提交 `1372e66` 的 SHA-256 一致，应用交付的 GPL 文本也与该提交一致。静态来源页和源码压缩包均带固定修订。离线重建曾因检出文件权限不同而生成不同归档，统一权限后复跑 **18 个静态文件**逐字节一致。Web 单测 **256/256**，静态分发 **3/3**。核验范围为所记录文件及许可，冻结 WASM 的完整 Rust 对应源码及权利确认仍待完成，OpenSpec **7/19**。 [tweb 来源与重建回执](evidence/local-web-tweb-pinned-source.json)

## 附件上传焦点与失败状态（2026-12-05）

用键盘发送、重试或取消附件时，焦点回到当前输入框。每个待发送文件的状态区在上传前已存在，失败时提供文件名和错误。Chromium 与 Playwright WebKit 兼容回归各 **58/58**，Web 单测 **256/256**。验证覆盖 390px 窄屏的状态区域、草稿、重试及迟到的取消结果。实际 VoiceOver 发声和新版 WASM 的真实附件链路仍待验收，OpenSpec **7/19**。 [附件可访问性回执](evidence/local-web-attachment-upload-accessibility.json)

## 远端挂断与待处理信令（2026-12-05）

定向用例先复现在线订阅和离线邮箱处理普通 ICE 时，后续终态未及时交付。修复后，两路均可在读到终态后直接结束当前通话，普通信令继续按顺序处理，邮箱只确认已处理条目。Chromium 和 Playwright WebKit 各通过 **5 项**中继回归，使用真实回环 Coturn 和受控信令验证 ICE 解密等待期间关闭接收端轨道与 WebRTC。Web 单测 **256/256**，复用原 WASM。生产设备加密链路仍待验收，OpenSpec **7/19**。 [远端挂断回执](evidence/local-web-call-terminal-priority.json)

## 浏览器通话链接续期（2026-12-05）

通话在线订阅和端点续期已与邮箱批次调度分开。Chromium 和 Playwright WebKit 在受控 SDK 下验证慢邮箱请求期间可以重建在线读、续期并接收终态。退出后晚到批次直接释放，未读取或确认。中继专项两个入口各通过 **5 项**，Web 单测 **253/253**。生产设备密文与新版 WASM 联验仍待完成，OpenSpec **7/19**。 [通话链接回执](evidence/local-web-call-link-renewal.json)

## 浏览器通话挂断顺序（2026-12-05）

浏览器挂断立即关闭本地媒体，已提交的邀约或应答请求结算后再提交同一通话终态。Chromium 和 Playwright WebKit 在回环 Coturn 与受控信令上通过正常双向音视频和延迟邀约的挂断回归。单测覆盖描述回执超时后继续尝试终态。Web 单测 **252/252**。生产设备密文和新版 WASM 联验仍待完成，OpenSpec **7/19**。 [挂断顺序回执](evidence/local-web-call-hangup-order.json)

## 干净 Docker 的浏览器私聊回复入口（2026-12-05）

统一矩阵已加入网页直接发送私聊回复，另有独立命令。用 Compose 内的专用初始化创建高位用户 ID 和私聊首序号。Chromium 与 Playwright WebKit 各验证一轮原消息到达与真实已读，页面及 PostgreSQL 均保留 `9007199254741001`，两轮资源已回收。现有 WASM 缺少发送回复导出，完整回复测试继续待新版 WASM。OpenSpec **7/19**。 [私聊回复 Docker 回执](evidence/local-web-docker-private-reply.json)

## 干净 Docker 浏览器矩阵入口（2026-12-05）

统一入口接通私聊、设备、Web Push、真实网页群聊及附件场景。受控测试验证缺少 SDK 导出或静态 WASM 摘要不一致时不启动 Docker，满足前置条件后依次调度。新夹具独立运行 Chromium 和 Playwright WebKit 各一轮，验证三账号登录、SQL/MinIO 初始状态及 Compose 回收，WebKit 另验证真实私聊收件。冻结包缺九项导出，群聊和附件矩阵未进入实际验收。OpenSpec **7/19**。 [矩阵回执](evidence/local-web-docker-browser-matrix.json)

## 会话内搜索的输入法和键盘定位（2026-12-05）

会话内搜索复用已有的输入法和方向键操作。Chromium 与 Playwright WebKit 的 390px 窄屏回归确认组字与候选 Enter 不发请求，正常 Enter 搜索，空页仍能续查，方向键和 Enter 定位完整服务端序号。定位后草稿和已读游标保持。Web 单测 **250/250**，静态分发 **3/3**。冻结 WASM 继续复用，浏览器经真实网关的搜索待新版导出。OpenSpec **7/19**。 [会话搜索回执](evidence/local-web-message-search-keyboard.json)

## SDK 发布检查恢复（2026-12-05）

按现有 SDK 和 Web IM 恢复历史与发布检查。源码门禁在工具链启动前验证历史作用域和诊断默认关闭，打包门禁核对五种输出及既有体积预算。通过 npm 正常入口执行的七项夹具回归覆盖缺失检查脚本、错误声明、空产物和超预算。冻结 Web WASM 原始体积约 **27.6 MiB**，超过发布上限 **16 MiB**。新 WASM 构建继续暂停，实际全目标发布仍待验收。OpenSpec **7/19**。 [发布检查回执](evidence/local-web-wasm-release-gates.json)

## SDK 静态检查与原生探针复验（2026-12-05）

两份原生探针改用 Tokio 单线程入口，群聊账号切换合同保留独立存储线程。SDK 静态检查及脚本回归 **7/7**，群聊 SQLite 合同 **20/20**。新编译的探针经真实 Auth 和 Wire2 验证建群确认丢失后的单群重放，以及原生发送私聊回复后的 Chromium 收件、原文跳转和已读。隔离数据库和角色均已回收，继续使用冻结 WASM。网页发起回复和群写入仍待验收，OpenSpec **7/19**。 [原生探针回执](evidence/local-web-async-native-probes.json)

## Web SDK 类型合同和打包（2026-12-05）

群创建、当前群身份、成员操作和四类消息操作已补齐两套公开 TypeScript 声明，并按实际运行包导出启用。夹具运行 SDK 包装脚本，五种输出均带齐声明，缺少原发布检查脚本时在工具链启动前报错。从 Web 源码归档独立离线安装、通过预检并重建，18 个静态文件逐字节一致，WASM 摘要保持一致。Web 单测 **249/249**，预检 **9/9**，静态分发 **3/3**。两份发布脚本仍缺失，全量 SDK 静态检查另有三处原生示例或测试待修。网页真实回复、群聊和附件继续待验收，OpenSpec **7/19**。 [SDK 交付回执](evidence/local-web-sdk-types-packaging.json)

## 当前 Linux 镜像的 Web Push（2026-12-05）

Chromium 和 Playwright WebKit 分别通过干净 Linux Docker 的通知验收。在线消息走 Wire2，浏览器关页后独立网关经回环 HTTPS 派发加密通知。503 触发重试，410 停用订阅，网关不再向停用端点发送。使用冻结 WASM，真实推送厂商、Safari 原生和生产通话仍待验证。 [Linux Web Push 回执](evidence/local-web-docker-push.json)

## 当前 Linux 镜像的远程退出验收（2026-12-05）

复用已安装系统组件与锁定 Cargo 缓存，从当前源码在 ARM64 容器离线编译完整 Auth、网关和迁移器。Chromium 和 Playwright WebKit 各通过一轮远程退出和两轮私聊基线验收。远程退出覆盖目标原连接关闭、其他设备和账号仍可收发及复登后旧请求返回 409。私聊基线覆盖中文收发、已读、账号隔离和响应丢失后的恢复。六轮 Compose 资源均已回收。 [当前 Linux 镜像验收回执](evidence/local-web-docker-managed-device-current-image.json)

## 原生 Safari 私聊验收入口（2026-12-05）

已加入 `test:acceptance:safari`。以 Playwright WebKit 执行同一验收步骤，与 Chromium 在真实 Auth 和 Wire2 上核对联系人搜索、双向中文、已读、全宽序号及复登历史。原生 Safari 27.2 的驱动报告未启用允许远程自动化，实际 Safari 会话仍待验收。 [Safari 验收入口回执](evidence/local-web-native-safari-entry.json)

## 关页推送不可用时的页面通知（2026-12-05）

浏览器明确拒绝 Web Push 而允许页面通知时，可以只开启聊天页打开期间的消息提醒。Chromium 和 Playwright WebKit 在真实 Auth 和 Wire2 上验收无正文通知、同设备复登恢复、关闭及零网关订阅写入。Web 单测 **249/249**，身份宿主 **14/14**，静态分发 **3/3**。Safari 真机与生产通话继续验收。 [页面通知回执](evidence/local-web-push-page-fallback.json)

## 附件卡片取消读取后的键盘焦点（2026-12-05）

取消预览或下载后回到发起该次读取的卡片按钮。Chromium 和 Playwright WebKit 各通过四项受控附件测试，覆盖取消后忽略迟到字节、重新预览、下载原件、读取授权撤回及关闭预览后的焦点恢复。Web 单测 **249/249**，分发 **3/3**。冻结包的旧 `FileManager` 使用单独的 HTTP 文件身份合同，独立 IM 的授权读取仍待 `downloadWire2Attachment` 生成包。 [卡片取消回执](evidence/local-web-attachment-card-cancel-focus.json)

## 远程退出时的浏览器推送（2026-12-05）

用完整 Auth 远程退出持有订阅的目标设备。回环 HTTPS 接收服务在撤销完成后才返回临时错误，真实网关据原订阅授权终止重试。另一台设备继续收件，目标同设备复登后绑定新版本并恢复推送。Chromium 和 Playwright WebKit 使用冻结 WASM 联验。单测 **249/249**，分发 **3/3**。Safari 真机推送及生产通话链路仍待验收。 [远程退出推送回执](evidence/local-web-push-remote-revocation.json)

## Linux 设备管理验收入口（2026-12-05）

新增干净 Docker 的远程退出验收命令，复用完整 Auth 的双设备与跨账号隔离断言。旧 Linux 镜像的正式进程缺少设备列表路由，验收按预期退出并回收本轮 Compose 资源。相同断言在 macOS 的完整 Auth 上通过 Chromium 和 Playwright WebKit。新版 Linux 镜像在 Debian 索引下载期间被 20 GiB 磁盘保护停止，正向验收待完成。 [Linux 设备验收回执](evidence/local-web-docker-managed-device-entry.json)

## 联系人搜索的输入法候选键（2026-12-05）

侧栏和联系人搜索弹窗统一识别组字结束后仍报告 `keyCode 229` 的按键。Chromium 和 Playwright WebKit 在 390px 窄屏重放候选键，核对未提前打开或提交搜索、结果焦点保持，以及正常键盘操作选中同名联系人后真实收发、已读及第三账号拒绝。Web 单测 **249/249**，分发 **3/3**。继续复用冻结 WASM，真实网页发送回复仍待验收。 [输入法回执](evidence/local-web-contact-ime-candidates.json)

## 静态源码归档的离线重建（2026-12-05）

源码包统一归档文件时间，检出和解压时间不参与产物校验。从两份独立目录解压并按锁文件离线安装依赖，修改其中一份的全部源码文件时间后重建。两次的 **18 个静态文件**均与原发布目录逐字节一致，含 `WEB-IM-SOURCES.tar.gz` 和 `SHA256SUMS`。源码包含 204 个条目，Web 单测 **248/248**，静态分发 **3/3**。沿用冻结 WASM，完整对应 Rust 源码与权利确认仍待完成，OpenSpec **7/19**。 [离线重建回执](evidence/local-web-static-rebuild-mtime.json)

## 完整 Auth 的其他设备远程退出（2026-12-05）

从已有原生产物固定包含设备列表与远程退出的完整 `mp-server`，并使用兼容迁移器准备隔离数据库。Chromium 与 Playwright WebKit 各通过真实远程退出验收。目标页的 Auth 轮询暂停时，实际 Wire2 关闭目标原连接。调用方与另一账号保持收发和真实已读，目标复登后恢复历史，旧版本退出请求返回 409。测试数据库及角色已回收。Linux Docker 的完整远程退出仍待验证，新的 WASM 构建继续暂停，OpenSpec **7/19**。 [完整 Auth 回执](evidence/local-web-full-auth-managed-devices.json)

## 干净 Docker 的第二台设备退出与账号隔离（2026-12-05）

Chromium 和 Playwright WebKit 各完成两轮干净 Docker 验收。Auth 已提交第二台设备退出后，浏览器夹具丢弃响应，页面通过真实会话检查确认 401 并离开原工作区，原 Wire2 连接关闭。第一台设备继续发送并收到了真实已读。第二台设备保留设备标识并使用新凭据切换到第三账号，拒绝旧会话链接，同一联系人的新会话没有继承历史和草稿。四轮 Compose 资源与临时账号文件均已回收。现有镜像的远程退出与完整浏览器矩阵仍待验收，OpenSpec **7/19**。 [设备隔离回执](evidence/local-web-docker-session-isolation.json)

## 双浏览器 SMTP 注册与验证码登录（2026-12-05）

Chromium 和 Playwright WebKit 各通过三项真实链路验收。浏览器从登录页发起邮件请求，由原生 Notify worker 投递到回环 SMTP，随后完成注册、直接验证码登录及连续五次密码失败后的验证。注册用户名固定为 16 位字母数字。另一账号可直接查找、发私聊并收到已读。复登保留用户名，发送成功后邮件队列清除验证码。宿主合同 **14/14**，身份单测 **29/29**，测试数据库和邮件角色已回收。外部生产 SMTP 和短信未纳入本轮验收，OpenSpec **7/19**。 [验收回执](evidence/local-web-smtp-auth-acceptance.json)

## 粘贴文件与当前版本干净 Docker 复验（2026-12-05）

网页现在处理仅有文件列表的剪贴板载荷，浏览器同时提供两种文件表示时每份附件只入队一次。双引擎受控 SDK 验证普通文本保持默认粘贴，以及提交后文件名、字节数和原附言。磁盘通过预检后，用当前静态产物和原 Linux 镜像复跑 **4 轮**干净 Docker 私聊验收。两个引擎各生成两轮独立账号，核对真实已读、连发、窄屏复登后原序号、第三账号拒绝和退出回收。Web 单测 **248/248**，静态分发 **3/3**，预检回归 **8/8**。现有 WASM 预检仍缺真实网页回复、群聊及附件的发件导出，OpenSpec **7/19**。 [回执](evidence/local-web-clipboard-filelist.json)

## 移动键盘与待发附件（2026-12-05）

待发附件和多行文本随聊天可视区缩小，队列单独滚动。Chromium 与 Playwright WebKit 在 390px 窄屏暂存 12 个文件，验证模拟键盘展开时发送按钮和输入区保持可见，收起后保留队列、草稿与选区。两个引擎使用真实 Auth 和 Wire2 复核历史跟随、锚点与缩放回退。浏览器兼容套件各 **55/55**，Web 单测 **248/248**，静态分发 **3/3**。网页附件真实上传和真机键盘仍待验收，OpenSpec **7/19**。 [移动键盘回执](evidence/local-web-composer-keyboard-attachments.json)

## 已加载历史返回最新（2026-12-05）

向上滚动或跳到已加载的引用原文后可用键盘返回最新。Chromium 与 Playwright WebKit 均通过 390px 窄屏真实 Auth、Wire2 和 PostgreSQL 联验。向上阅读时旧锚点及已读游标保持原值，返回末尾后按完整服务端序号推进。Chromium 另实测跨页读取的 56 条消息和当前草稿在返回后保留。搜索和跨页定位继续按现有授权路径读取最新页。双浏览器兼容套件各 **54/54**，Web 单测 **248/248**，静态分发 **3/3**。新的 WASM 构建继续暂停，OpenSpec **7/19**。 [返回最新回执](evidence/local-web-return-latest.json)

## 发送焦点与真实双浏览器连发（2026-12-05）

发送按钮在本地入队前把焦点交回输入框，异步确认只清理原草稿。Chromium 和 Playwright WebKit 用真实 Auth、Wire2 与隔离 PostgreSQL 各发送四条中文消息，核对四个完整序号、顺序、无重复、已读和 390px 复登恢复。Web 单测 **248/248**，静态分发 **3/3**。新增的干净 Docker 连发用例因磁盘低于 20 GiB 未启动。冻结 WASM 保持原摘要，OpenSpec 仍为 **7/19**。 [连续发送回执](evidence/local-web-compose-send-focus.json)

## 附件明确不可用后由网页重新上传（2026-12-05）

最终 404 后，可用原文件和附言开启新的上传。中途中断时复用新消息标识，原拒绝保留。Chromium 和 Playwright WebKit 用受控 SDK 核对原始字节、历史只有一条附件以及当前输入框的长草稿保持原样。最终 403 只可移除。两套浏览器兼容用例各 **53/53**，Web 单测 **248/248**，静态分发 **3/3**。冻结 WASM 摘要一致，真实网页至网关的附件上传仍待含对应导出的生成包。OpenSpec 保持 **7/19**。 [重新上传回执](evidence/local-web-attachment-retry-after-rejection.json)

## 附件确认后失权的提交回执（2026-12-05）

上传已确认的群附件在发送者被移除后得到最终拒绝。不再可用的私聊附件引用也得到明确拒绝，队列中的下一条私聊可继续提交。真实 Auth、Wire2、PostgreSQL 和 MinIO 验证再次入群后原拒绝保持，暂存文件始终没有可读消息引用。新的 WASM 构建继续暂停，OpenSpec 保持 **7/19**。 [失权提交回执](evidence/local-web-attachment-removal-rejection.json)

## 真实网页群聊验收入口与回复拒绝（2026-12-05）

新增三个真实账号的网页群聊验收入口，覆盖建群、邀请、管理员变更、资料更新、回复、复登补齐及离群后的权限区间。Chromium 和 Playwright WebKit 已用受控 SDK 验证建群和邀请交互。冻结包预检发现六项缺失导出，在启动 Docker 前返回。原生 SDK 与真实网关已复现并修复离群期间的回复被拒绝后仍堵住发件箱的问题。修复后可见回复顺序提交且只存一条。完整网页联验待新版 WASM，OpenSpec 保持 **7/19**。 [群聊验收回执](evidence/local-web-browser-group-lifecycle.json)

## 群成员搜索的 Unicode 与同名账号选择（2026-12-05）

建群、邀请与私聊查找共用 Unicode 查询校验和方向键选择。Chromium 和 Playwright WebKit 用受控 SDK 验证 65 个码点被拒绝、64 个表情字符前后带空白仍可查找、组字期间保持输入，以及同名目标显示用户名并提交精确账号。真实 Auth 和 Wire2 另验证两个 64 码点同名账号的私聊投递、已读和第三账号拒绝。OpenSpec 保持 **7/19**。 [联系人搜索回执](evidence/local-web-group-contact-search.json)

## 浏览器端确认重复通话信令（2026-12-05）

来电等待期间，重复 ICE 候选只占一个队列位置。控制器只处理一次同一份应答和 ICE，并确认邮箱副本。Chromium 与 Playwright WebKit 使用受控加密信令、测试邮箱和真实 Coturn 验证重投、音视频收发及挂断。Web 单测 **247/247**，静态分发 **3/3**。生产设备加密和新版 WASM 的真实网关联验仍待完成，OpenSpec 保持 **7/19**。 [信令重投回执](evidence/local-web-call-replay.json)

## 离线通话的多条 ICE 候选（2026-12-05）

独立网关用固定长度的条目标识保存不同 ICE 密文。真实 Auth、Wire2 和 PostgreSQL 验证接收端复连后读回一条应答和两条候选，原密文重试复用条目，确认一条候选后另一条仍可拉取。Chromium 与 Playwright WebKit 的回环 TURN 套件各通过 4 项。生产设备加密与新版 WASM 联验待完成，OpenSpec 保持 **7/19**。 [离线候选回执](evidence/local-web-offline-ice.json)

## 窄屏联系人键盘选择（2026-12-05）

从侧栏按昵称查询后，可以用 ↑、↓ 在输入框和结果间移动焦点，并按 Enter 打开聚焦账号。同名结果按公开用户名区分，查询取消后保留原筛选，成功打开后清除筛选。Chromium 和 Playwright WebKit 各用三个真实账号验证目标收到消息、原发送方收到已读、另一同名账号无法打开该会话链接。Web 单测 **245/245**。第 2.2 项仍待浏览器直接发送回复，OpenSpec 保持 **7/19**。 [键盘选择回执](evidence/local-web-contact-keyboard.json)

## 冻结包干净 Docker 私聊恢复复验（2026-12-05）

使用现有 Linux ARM64 镜像和同一组静态文件，Chromium 与 Playwright WebKit 各完成两轮干净环境验收。每轮生成三个隔离账号，验证双向中文消息、真实已读、390px 窄屏复登后原序号恢复、第三账号的链接访问拒绝，以及容器、网络、卷和临时账号文件回收。通过 HTTP 核对静态清单和冻结 WASM。Safari 27.2 驱动可访问，自动化会话要求先开启相应设置。完整浏览器矩阵仍待新版 WASM，OpenSpec 保持 **7/19**。 [复验回执](evidence/local-web-frozen-docker-private-history.json)

## 冻结 WASM 候选源码与交付包复验（2026-12-05）

从历史基线和原构建前的记录恢复四个 Rust 文件。重放到中间版本时，`client.rs` 的 SHA-256 与当时浏览器身份回执一致。另在干净基线应用补丁，四个文件摘要一致，离线 Cargo 解析的 169 个注册表依赖和 6 个本地 crate 与现有清单一致。静态包补齐原 Cargo 环境变量，采用锁定依赖从 Web 源码归档离线重建，18 个文件逐字节一致。候选 Rust 源码仍需按原命令生成并比对 WASM，`AB-P0-13` 权利确认仍待完成。OpenSpec 保持 **7/19**。 [源码恢复回执](evidence/local-web-frozen-wasm-source-recovery.json)

## 浏览器真实回复和附件收发验收入口（2026-12-05）

新增网页直接发送回复及附件的专用命令。附件用例从 file picker 在私聊和网页创建的普通群各发送四种文件，收件浏览器下载并核对摘要，另验证第三账号拒绝和正式对象数量。两个命令在冻结包下均在启动服务前列出缺少的导出。预检 7/7，Chromium 和 Playwright WebKit 受控界面回归各 4/4，分发 3/3。真实发件仍待新版 WASM 实测，OpenSpec 保持 **7/19**。 [验收入口回执](evidence/local-web-browser-writes-preflight.json)

## 附件读取端口退役与真实历史复验（2026-12-05）

附件读取端口或字节元数据变更时，卡片终止未完成的读取、关闭预览并释放对象 URL。Chromium 和 Playwright WebKit 经受控 SDK 验证旧预览无法读取、迟到原件没有触发下载，以及恢复后重新解码和键盘焦点归位。两个引擎另以真实 Auth、Wire2、PostgreSQL 和 MinIO 验证四类私聊附件历史与窄屏复登。每轮的原生接收方核对八个对象的 SHA-256，第三账号八次读取均被拒绝。冻结 WASM 仍缺少实例级附件读取及上传导出。Web 单测 244/244，分发验收 3/3，OpenSpec 保持 **7/19**。 [读取生命周期回执](evidence/local-web-attachment-reader-scope.json)

## 私聊列表真实续页与历史联系人隔离（2026-12-05）

Chromium 和 Playwright WebKit 用真实 Auth、Wire2 和 PostgreSQL 验证了 390px 窄屏续页。测试数据库有 53 条私聊，首屏的一名历史联系人已失去资料访问资格。网页保留 SDK 的原始偏移，首屏显示 49 条，续页后合计显示 52 条授权会话。打开末页私聊、返回列表及再次打开后草稿仍在。真实发出全宽序号消息并收到已读后，会话升到首位，已加载会话保留，第三账号无法访问链接。Web 单测 243/243，静态分发 3/3。第 2.2 项仍待浏览器直接发出回复，OpenSpec 保持 **7/19**。 [续页验收回执](evidence/local-web-private-dialog-pages-live.json)

## 私聊设备通话界面（2026-12-05）

在提供通话端口的宿主下，私聊界面已接入设备选择、语音和视频呼出、来电、拒接及挂断。Chromium 和 Playwright WebKit 各用两个独立页面验证视频通话，窄屏接听时已先收到 ICE，接听前未采集媒体。双方经回环 Coturn 收到音频和视频 RTP，挂断关闭两个连接并停止本地轨道。测试还验证离线邀约的确认时机、远端撤回及迟到句柄释放。真实三账号 Auth 回归和 242 项 Web 单测通过。生产设备加密和新版 WASM 联验仍待完成，OpenSpec 保持 **7/19**。 [聊天页验收回执](evidence/local-web-call-workspace.json)

## 网页认证通话运行时（2026-12-05）

带有宿主设备加密组件及所需 SDK 导出的浏览器 Auth 运行时可提供通话端口。通话端口绑定当前设备，管理中继端点续期、在线订阅、离线补收及原批次确认。测试验证退出停止续期、清理迟到登记与句柄、同设备换连接时释放原媒体和跨设备替换拒绝。Chromium 与 Playwright WebKit 用该端口创建实际 TURN 媒体。默认聊天页仍在等待生产设备加密、界面及新版 WASM，OpenSpec 保持 **7/19**。 [运行时回执](evidence/local-web-call-runtime-link.json)

## 网页通话信令与媒体控制器（2026-12-05）

网页通话控制器把指定设备的邀约、应答和 ICE 接到中继 WebRTC。验证网关确认前保留本地 ICE，其他设备的应答在解密前拒绝，远端关闭时释放已有和延迟返回的轨道。Chromium 与 Playwright WebKit 使用受控设备加密及信令端口，经真实回环 Coturn 收到可测量的音视频 RTP 并结束媒体。正式设备加密组件、界面和生成包验收继续推进，OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-relay-call-controller.json)

## 浏览器信令提交与离线通话解析（2026-12-05）

浏览器绑定源码提供同应用指定设备的邀约、应答、ICE、拒接与挂断句柄。邮箱批次可按原条目 ID 读取与在线订阅一致的类型化事件，保持密文字节和完整设备坐标。真实 Auth 和 Wire2 验证未知通话的离线邀约、应答和 ICE 补收，以及挂断终态和原连接退役后的批次拒绝。WASM 构建暂停，网页加密组件及媒体界面联验待推进。OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-wire2-call-browser-api.json)

## 中继通话设备登记与发现（2026-12-05）

SDK 复用当前 Auth 设备凭据登记 60 秒有效的仅中继端点，并在同应用按被叫账号列出有效设备。真实 Auth、WSS 与 PostgreSQL 验证同账号另一设备的证书被拒绝，旧句柄撤销后新登记仍可发现，按发现结果发起的邀约到达指定在线设备。Web 绑定源码提供登记、发现及撤销接口。网页产品通话仍需接入经审查的加密实现和界面，并用新版 WASM 联验。OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-wire2-call-registry.json)

## 指定设备的在线通话事件（2026-12-05）

SDK 订阅当前已认证 Wire2 v2 连接的通话事件，离开原连接时结束读取等待。真实 Auth、独立 WSS 和 PostgreSQL 的两账号三设备用例验证在线邀约、应答、ICE 和挂断，同账号另一设备未收到事件。在线信令未进入邮箱，挂断仍有可补收的终态。浏览器绑定源码保留完整设备标识与密文字节，原生目标编译和两套 TypeScript 声明通过。网页产品仍需经审查的设备加密组件、媒体界面和新版 WASM。OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-wire2-call-online.json)

## 指定设备的通话信令与终态补收（2026-12-05）

Rust SDK 的通话句柄绑定当前 Wire2 设备和一个同应用对端。真实 Auth、独立 WSS 和 PostgreSQL 验证邀约、应答、ICE、拒接及挂断的离线补收，且同账号另一台已注册设备无权代为应答。旧连接句柄在重连后拒绝挂断。Chromium 和 Playwright WebKit 复核真实设备的 TURN 配置可申请到中继候选。信令探针使用固定测试字节，网页产品通话仍需经审查的设备加密组件、在线事件接线和新版 WASM。OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-wire2-call-lifecycle.json)

## 普通群名称和简介编辑（2026-12-04）

群成员面板支持独立编辑名称和简介。真实 Auth、独立 WSS 和 PostgreSQL 验证群主更新、成员与缺少资料权限的管理员拒绝、跨应用拒绝、移除后拒绝、相同值重复提交不增加账户 SEQ，以及另一设备在线接收和断线补齐。Chromium 与 Playwright WebKit 在受控 SDK 上验证窄屏键盘保存、分别编辑两字段、远端改名时保留草稿。Web 单测 **233/233**，真实浏览器写入等待新版 WASM，OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-group-info.json)

## 普通群附件权限与预览清理（2026-12-04）

真实 Auth、WSS、PostgreSQL 和 MinIO 上，同一文件连接在成员被移除后拒绝四类群附件，私聊和原发送者访问保持授权。重新加入后核对原四类群附件摘要，离群期间的对象仍被拒绝。重入后发送的新附件以范围读取核对 **262,181 字节**和完整 SHA-256。Chromium 和 Playwright WebKit 的受控测试确认查看器在文件明确不可用或群成员失权后释放 Blob URL。两个引擎还通过真实 Auth 和冻结 WASM 复验私聊四类附件的历史与复登回读。Web 单测 **232/232**，完整浏览器文件上传、播放和下载继续等待新版 WASM，OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-group-attachment-access.json)

## 普通群输入状态（2026-12-04）

真实 Auth、Redis 和两台独立 WSS 网关验证群输入开始与取消、跨应用拒绝、成员邀请后的多人投递、离群后的拒绝及持久位置不变。Chromium 与 Playwright WebKit 通过窄屏受控测试，核对多人提示独立清除、会话切换保留草稿和失去权限后退回列表。Web 单测 **231/231**，独立静态包继续使用冻结 WASM。真实网页提交仍待新版生成包，OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-basic-group-typing.json)

## 冻结 WASM 的 Rust 许可随包交付（2026-12-04）

从二进制确认 Rust 1.96.0、wasm-bindgen 0.2.130 和 93 个带版本的注册表 crate 路径。以基线 Cargo 目标解析核对 169 个注册表 crate 的归档 SHA-256 和许可，四份缺少正文的发布归档补记上游来源。静态包包含 Rust 许可清单和工具链版权文本，实际输出的 WASM 摘要不匹配时构建会失败。Web 单测 **229/229**，分发 **3/3**，从源码包离线重建的 **18 个静态文件**逐字节一致。完整对应 Rust 源码及 `AB-P0-13` 权利确认仍待完成。新 WASM 构建继续暂停，OpenSpec 保持 **7/19**。 [验收回执](evidence/local-web-frozen-wasm-rust-notices.json)

## 普通群会话置顶（2026-12-04）

普通群和私聊共用账号的置顶排序。真实 Auth、独立 WSS 与 PostgreSQL 验证普通成员自用、跨应用和非成员拒绝、同一账号的第二台设备实时排序、全新设备从快照恢复，以及离群后离线重入清除旧置顶。IM 0159 验证有活动群置顶时阻止回退，回退重应用保留私聊顺序。Chromium 和 Playwright WebKit 的受控入口验证窄屏键盘操作和草稿保留，Web 单测 **229/229**，新 WASM 构建继续暂停。真实网页提交仍待新版生成包，OpenSpec 保持 **7/19**。 [普通群置顶回执](evidence/local-basic-group-dialog-pin.json)

## 当前会话新消息的独立播报（2026-12-04）

聊天记录保留导航语义，独立状态区合并当前会话的已确认入站计数。Chromium 和 Playwright WebKit 排除首次历史、旧页、重复及其他作用域事件，核对同一会话的未读增长只走一条播报路径，以及切回列表时清空待播状态。双引擎真实 Auth 和 Wire2 回归覆盖向上阅读期间收到新消息并保持读游标。读屏实际发声继续待验收，OpenSpec 保持 **7/19**。 [双引擎回执](evidence/local-web-current-message-announcement.json)

## 可重建的 Web 源码交付（2026-12-04）

独立静态包增加可下载且受 `SHA256SUMS` 覆盖的 `WEB-IM-SOURCES.tar.gz`。源码档案包含 182 个文件及当前冻结 SDK，使用固定归档所有者和不含时间戳的压缩头。在无依赖的临时目录解压，通过锁定依赖重建后逐字节核对 **16 个交付文件**，含档案自身和校验清单。网页单测 **226/226**、分发 **2/2**，冻结 WASM 摘要一致。已找回最后一次 WASM 生成命令，完整 Rust 源码快照与对应依赖许可尚待核对。OpenSpec 保持 **7/19**。 [源码验收回执](evidence/local-web-source-archive.json)

## 当前 Wire2 设备的离线 P2P 邮箱（2026-12-04）

`AccountSession` 与 `MessagingClient` 源码已接入实例级邮箱。拉取时校验当前设备与整批条目，应用处理成功后确认该批次的子集。真实 Auth 和独立 WSS 验证双方登记签发证书，发起离线邀约后目标设备重连拉到相同密文字节，另一台同账号设备读不到，重复拉取保持原条目直到显式确认。重复确认返回已无该条目，后续拉取为空。绑定和两套 TypeScript 声明通过编译检查。网页生成包和生产加密信令继续待验收，OpenSpec 保持 **7/19**。 [设备邮箱回执](evidence/local-web-bound-p2p-mailbox.json)

## 联系人在线状态双网关验收（2026-12-04）

真实 Auth 及两个独立 WSS 网关通过 `users.getFullUser` 验证远端设备在线及到期时间、远端网关关闭后的离线、Redis 已登记节点未应答时省略状态。另一应用的在线设备视图为空，跨宿主资料查询返回 404。同一公开用户名为 16 位字母数字，更新昵称后保持不变。独立 WSS 兼容回归覆盖当前全部 202 个退役编号，包含 F5 D10 退役的旧频道与论坛方法。浏览器通过新 WASM 读取真实状态仍待验收，OpenSpec 保持 **7/19**。 [双网关回执](evidence/local-web-contact-presence-gateway.json)

普通和启用 P2P 两种模式的完整进程合同均通过。P2P 模式额外核对真实设备证书、在线呼叫信令、离线邮箱重投与确认，以及吊销后旧证明被拒绝。测试只启动回环服务，已回收本轮临时数据库和 Redis 实例。冻结 WASM 包和静态产物摘要一致。

## 网页分片直传与续传（2026-12-04）

网页上传队列和 WASM 绑定源码已接入预签名分片。当前工作区保留已确认分片的 ETag，失败重试复用原文件及上传句柄，移除失败的草稿可取消暂存上传。Chromium 和 Playwright WebKit 通过原生 SDK 建立真实 Auth/WSS 并使用网页 PUT 适配器，阻断第二片两次，替换文件连接后继续上传。修复 Wire2 压缩响应遵守现有解压预算后，授权收件方在两个引擎的测试中核对 5,242,903 字节及同一 SHA-256。SDK 单测 **951** 项通过，Web 单测 **226/226**。冻结 WASM 摘要一致，实际聊天输入栏使用新绑定的验收仍待构建恢复。OpenSpec **7/19**。 [网页分片回执](evidence/local-web-attachment-direct-multipart.json)

## 独立网关预签名分片直传（2026-12-04）

现有直传开关注册分片初始化、续签和确认。独立文件通道可为目标会话签发绑定长度和分片编号的 S3 PUT。受限 PostgreSQL 与真实 MinIO 实测上传 5 MiB 首片，再续签 23 字节尾片，校验错误回执及越权，完成后可按当前会话授权下载跨片范围。取消释放未完成分片，暂存回收保留已提交附件。IM 库 **938** 项通过，受限 PostgreSQL 普通合同 **69** 项通过，生产 WSS 的代理和单对象直传回归通过，冻结 WASM 保持原摘要。网页分片直传接入及新 WASM 联验继续跟踪，整体仍为 **7/19**。 [分片直传回执](evidence/local-attachment-direct-multipart.json)

## 同一浏览器复登后恢复关页通知（2026-12-04）

复登会取得新 Auth 会话。旧会话仍有效时，现有浏览器经独立网关重新登记会返回 409。IM 0157 允许同一 Web 设备的较新会话凭原版本转移订阅，旧会话失去修改新版本的权限。页面先暂停旧通知，用户重新开启后恢复。Chromium 原生 PushManager 与 FCM 实测关页收到新版本通知并可定位原消息，Playwright WebKit 的订阅转移、隔离及回环 HTTPS 派发通过。受限 PostgreSQL **23/23**，迁移回退与重应用、Web 单测 **223/223**、宿主 **14/14**。OpenSpec 仍为 **7/19**，WASM 摘要一致。 [复登验收回执](evidence/local-web-push-reopen.json)

## Wire2 通话中继配置（2026-12-04）

SDK 增加当前设备绑定的 `getWire2TurnGrant`。原生 SDK 通过真实 Auth 与 WSS 读取独立网关配置，Chromium 和 Playwright WebKit 复用该配置和过期回执，均从回环 Coturn 获得中继候选。原生合同覆盖账号错配、设备变更、无 TURN、误填 STUN 和过期。Web 绑定通过原生目标编译检查，冻结 WASM 摘要一致。网页通话入口、端到端加密信令、离线邮箱与 Safari 真机继续跟踪，OpenSpec 仍为 **7/19**。 [TURN 配置回执](evidence/local-web-wire2-turn-grant.json)

## WebKit 登录与通知注册解耦（2026-12-04）

同一 Auth、PostgreSQL 与网关下，对照包可连接。修复前，推送开启时已交换 Wire2 帧，页面却停在主动注册 Worker 的阶段。首次注册移到点击「开启消息通知」后，基线和修复后的静态包都通过登录对照。Playwright WebKit 的订阅及回环 HTTPS 派发回归 **2/2**，兼容套件 **42/42**。Chromium 原生 PushManager、FCM 关页收件及取消订阅仍通过。Safari 真机与通话产品信令继续跟踪，OpenSpec **7/19**，现有 WASM 摘要一致。 [复验回执](evidence/local-webkit-push-lazy-worker.json)

## Chromium 原生 Web Push 关页收件（2026-12-04）

网页通知开关已接入 PushManager 和 Service Worker。独立 Chrome 配置中用原生接口登记 FCM 订阅，取消订阅后再启用，关闭聊天页后从另一账号发送真实私聊，Worker 仍显示无正文通知。按通知地址复登可聚焦原消息，第三账号被拒绝。通知点击的路由构造和活动窗口复用通过 Worker 合同。Playwright WebKit 本轮在等待 Wire2 连接时超时，当前静态包的 WebKit 回归、Safari 真机和通话产品信令继续在 5.2 跟踪。整体 **7/19**，WASM 摘要一致。 [关页收件回执](evidence/local-web-push-worker.json)

## 已提交私聊的 Web Push 派发（2026-12-04）

独立网关接通已提交私聊的浏览器外推，复用横跨节点的在线设备视图和受限 PostgreSQL 重试。首次派发和重试核对消息未读状态、离线设备、原 Auth 会话及订阅版本。Chromium 和 Playwright WebKit 真实私聊闭合至本地 HTTPS 推送服务，验证在线设备无外推、503 重试结算成功、410 精确停用及被撤销设备无后续派发。接收者密钥只解出不透明会话引用、消息序号与订阅版本。PushManager、Service Worker、通知点击和关页实际收件待验收，OpenSpec 仍为 **7/19**，新 WASM 构建仍暂停。 [派发验收回执](evidence/local-web-push-delivery.json)

## 同源 Web Push 订阅接口（2026-12-04）

Chromium 和 Playwright WebKit 通过真实 Auth、独立网关与 PostgreSQL，分别验证同源查询、启用、幂等重试和停用。核对 VAPID 公钥、密文写入、未配置推送来源拒绝、账号隔离、旧版本 409 和设备退出后 401。受限 PostgreSQL 断言 **19/19**，IM 原生库 **938 通过、0 失败、5 项忽略**，宿主 **14/14**，Web 单测 **220/220**。联验使用符合协议的订阅测试参数，PushManager、消息派发、Service Worker 和关页收件继续实施。OpenSpec 保持 **7/19**，冻结 WASM 摘要不变。 [订阅接口回执](evidence/local-web-push-subscription-http.json)

## 关页推送设备订阅存储（2026-12-04）

新增 IM 0155，按租户、应用、账号和设备保存订阅，投递查询复核原 Auth 设备会话。密文绑定会话与版本，停用清除密文并保留版本。实际 PostgreSQL 限权角色断言 **15/15**，覆盖跨作用域拒绝、同设备复登、停用重放和迟到供应商结果。迁移回退后重新应用及以当前迁移工具全新初始化均通过，测试数据库已回收。IM 原生库 **937 通过、0 失败、5 项忽略**，含订阅密文和 HTTPS 回环回归。浏览器订阅、派发接线和关页收件仍待实施，OpenSpec 保持 **7/19**，WASM 保持暂停。 [订阅验收回执](evidence/local-web-push-registry.json)

## 关页推送传输层（2026-12-04）

IM 原生库已实现 Web Push 订阅参数校验、RFC 8291 加密、VAPID 签名和 HTTPS 发送。`mp-im` 的 Web Push 专项测试 **4/4**，覆盖标准密文向量、精确来源限制、HTTPS 回环投递、失效和重试响应以及忽略重定向。设备绑定的订阅、已提交消息派发接入、Service Worker 和关闭页面后的实际浏览器收件仍待完成，5.2 保持未勾选。OpenSpec 严格校验通过，仍为 **7/19**，现有 WASM 摘要一致。

## 同账号其他设备管理（2026-12-04）

通过「账号与设备」查看同宿主的原生账号绑定设备并退出另一设备。Auth 沿用现有设备凭据和设备族撤销。受限 PostgreSQL 与真实 Auth HTTP 合同通过跨宿主、跨账号拒绝和旧版本保护。Chromium 和 Playwright WebKit 使用冻结 WASM 双设备联验。目标页暂停 Auth 轮询时，原 Wire2 连接由网关关闭。当前设备和另一账号继续收发及确认已读，目标重新登录后旧退出请求返回 409。 [设备验收回执](evidence/local-web-managed-devices.json) [双设备 Wire2 回执](evidence/local-web-managed-device-wire2.json)

## 联系人在线状态（2026-12-04）

独立网关授权资料查询后复用跨节点在线设备视图。完整空视图确认离线，查询不完整则省略状态。Web 和 SDK 源码已接入精确资料的状态投影，两个引擎经受控 SDK 核对在线到期、本端断开和重连后的离线。Chromium 和 Playwright WebKit 浏览器兼容套件各通过 41 项，独立网关 Cargo 编译检查通过，冻结 WASM 摘要一致。双节点真实资料 RPC 见上方后续回执，浏览器从真实网关获取状态仍待验收，5.1 保持未完成。 [网页状态回执](evidence/local-web-contact-presence.json)

## 跨页跳转回复引用（2026-12-04）

回复原消息不在当前页时，沿当前会话的授权历史按作者和完整消息标识查找。可取消查询，未找到时保留当前记录，找到后聚焦原消息并可返回最新。Chromium 和 Playwright WebKit 用同一冻结 WASM 接收真实原生回复，在原消息后已有 51 条新消息的情况下完成窄屏跨页跳转。浏览器直接发送回复仍待生成包，2.2 保持未勾选。 [跨页回复回执](evidence/local-web-reply-history.json)

## 静态交付目录与产物校验（2026-12-04）

独立产物现在附带 `DEPLOYMENT.md`、`TWEB_SOURCES.md` 和 `SHA256SUMS`。分发测试能检出只替换脚本的混包。Chromium 与 WebKit 在真实本地 Auth 和 Wire2 上复跑升级、回退、双向消息与已读，新包的 13 个静态文件经 HTTP 逐一校验。冻结 WASM 对应源码与依赖材料在正式交付阶段仍需按生成记录核对。 [静态交付回执](evidence/local-web-static-delivery.json)

## 浏览器通话提前挂断的媒体释放（2026-12-04）

媒体层在向协商队列提交前接管轨道，挂断会释放待加入和已生效的轨道。Chromium 仿真设备核对摄像头和麦克风轨道从 `live` 到 `ended`；Chromium 与 WebKit 的真实回环 TURN 仍收到音视频 RTP。产品通话入口与设备认证信令继续待验收，5.2 保持未勾选。 [媒体释放回执](evidence/local-web-call-track-release.json)

## 联系人搜索输入与同名结果（2026-12-04）

侧栏及新建会话统一按现有 SDK 的 Unicode 码点合同校验关键词。组字期间不提交，同名结果提供各自的公开用户名，打开会话前再次核对精确的用户 ID。Chromium 与 Playwright WebKit 在真实 Auth 和 Wire2 上分别验证三个账号的独立 16 位用户名、两个 64 码点同昵称结果、草稿隔离及实际消息送达。 [联系人搜索边界回执](evidence/local-web-contact-search-unicode.json)

## 浏览器消息通知定位（2026-12-04）

点击提醒按准确的消息序号读取当前权限下的历史，聚焦原消息。若原消息已撤回或不在可见范围内，进入有权会话的最新页。定位旧历史保留较新消息的已读位置，仍可返回最新。关闭网页后的推送及通话产品入口仍待验收。 [通知跳转回执](evidence/local-web-notification-anchor.json)

## 当前设备退出响应丢失后的恢复（2026-12-04）

退出先关闭工作区和 Wire2。收到不确定结果时复用同源 Auth 会话核验。会话仍有效或核验失败时在关闭的工作区之外重试；已确认撤销时清除凭据并释放租约。其他设备的列举和撤销继续依赖面向用户的授权合同。 [退出恢复回执](evidence/local-web-logout-recovery.json)

## 在附件预览中下载原件（2026-12-04）

图片和音视频查看器直接提供「下载原文件」，按当前会话授权重新读取，保留当前预览并支持重试和取消。浏览器受控 SDK 用例逐字节对照下载的图片、视频、音频和普通文件。真实浏览器接收用例按当前 SDK 能力验收卡片和下载。4.3、4.4 的真实网页字节链路仍需包含 `downloadWire2Attachment` 等入口的生成包。 [附件原件下载回执](evidence/local-web-attachment-viewer-download.json)

## 会话内搜索结果跳转（2026-12-04）

跳转前按准确序号读取历史。消息已撤回或不可见时移除该项结果，将键盘焦点还给搜索框，并保留剩余命中和分页游标。两种情况通过单测，Chromium 和 WebKit 经受控 SDK 核对空页续查、撤回后继续定位、草稿保留与不推进已读位置。网页搜索到真实网关的联合验证继续等待包含搜索入口的生成包，3.3 保持未勾选。 [搜索跳转回执](evidence/local-web-search-result-availability.json)

## 文本入队结果丢失后的恢复（2026-12-04）

文本和回复的 SDK 入队结果未知时，原会话保留待确认的消息，随后按原 UUID、正文和回复目标重试或核对耐久回执。已有草稿可以继续编辑。浏览器联验在实际 WASM 写入 IndexedDB 后模拟返回异常，核对原队列行和双方各一条文本。回复的恢复逻辑由前端单测验证，真实网页回复仍待新版 WASM。 [文本提交恢复回执](evidence/local-web-text-submit-recovery.json)

## 私聊已读时机（2026-12-04）

统一自动跟随与已读的会话末尾判定。窄屏向上滚动后，新消息不再拉动阅读位置；打开模态弹窗时延后已读，关闭后重新核对会话是否可见。Chromium 与 WebKit 各通过真实 Auth、Wire2 和受限 PostgreSQL 联验，核对旧游标、恢复时机和最终全宽序号。前端回归覆盖同位置重复请求与迟到回执。网页回复发送仍需新版 WASM。 [已读时机回执](evidence/local-web-visible-read-receipts.json)

## 附件上传重试与提交恢复（2026-12-04）

上传重试采用本次 SDK 回调的进度，忽略旧尝试的回调，允许修改首次提交前的附言。结果未知时保留原文件引用、消息标识和附言，并继续查询耐久回执。Chromium 与 Playwright WebKit 各通过四项网页受控 SDK 验收，覆盖上传取消、迟到结果、窄屏会话隔离和原消息只提交一次。真实网页上传和文件字节联验等待新版 WASM，4.1 继续跟踪。 [附件重试与取消回执](evidence/local-web-attachment-submit-recovery.json)

## 附件解码失败后的下载（2026-12-04）

图片、音频或视频解码失败后，弹窗立即释放预览 URL，保留「下载原文件」并重新核验当前读取权限。Chromium 和 Playwright WebKit 各通过五项浏览器媒体回归，损坏的 PNG 和 MP4 下载字节与原始输入一致。真实 Chromium 私聊历史显示四类附件及冻结包读取限制，原生探针核对私聊和普通群的八份摘要及第三账号拒绝。真实网页授权下载等待新版 WASM，4.3 保持未勾选。 [附件解码与下载回执](evidence/local-web-attachment-preview-fallback.json)

## 侧栏搜索及网页版本切换（2026-12-04）

侧栏可用同一个输入查找已加载的会话与公开用户。确认搜索后以用户名或昵称查询服务器，选择结果时重新核对身份并打开会话。Chromium 和 WebKit 均通过真实登录与网关联验，并在同一地址按旧版、新版、回退旧版顺序运行。两版各提交一条消息，双方各有一条真实已读，回退后原会话地址、设备标识和两个消息序号保持一致。复用同一冻结 WASM，跨 SDK 版本与完整附件矩阵继续验收。 [侧栏搜索与版本切换回执](evidence/local-web-sidebar-search-release-switch.json)

## 附件预签名直传回退（2026-12-04）

撤下同源宿主公开的直传源，并在保留应用、数据库、端口和桶的条件下重新启动独立网关。关闭后实际文件协议不再取得直传授权，既有代理和分片对象仍可重放、下载，且可创建新的代理和分片对象。此前 320,032 字节的直传正式对象 SHA-256 一致。Chromium 复登原会话链接显示原附件，第三账号被拒绝。两个网页版本切换和浏览器附件字节读取继续验收。 [直传回退回执](evidence/local-web-direct-upload-rollback.json)

## 已提交历史恢复与交付文档（2026-12-04）

Chromium 和 Playwright WebKit 使用同一份静态产物，在真实 Auth、独立 Wire2 网关与本地 MinIO 上各通过一次测试。确认发送后仅清除隔离浏览器的发件箱，保留设备密钥，复登原私聊地址后恢复同一条已提交文本和四类附件卡片。两次都核对消息序号、八份正式附件对象和暂不可用的会话内搜索。更新了部署与回退命令及网关能力台账。静态版本切换与真实网页附件读写继续验收，5.3 和 5.4 保持未勾选。 [本地存储恢复回执](evidence/local-web-cache-recovery.json)

## 独立附件存储（2026-12-04）

当前独立网关在回环 MinIO 验证代理上传、分片及 Chromium 和 WebKit 的单对象预签名直传。受限实库核对双方访问、跨会话和跨租户拒绝、范围读取、过期回执与回收。网关回收后桶内保留三份消息引用对象，匿名直读返回 403。三账号媒体测试另确认私聊及普通群的八个 SHA-256、第三账号八次被拒，以及 Chromium 窄屏复登恢复四类私聊附件。4.2 已结项，正式桶策略和完整网页媒体矩阵继续跟踪。 [附件存储结项回执](evidence/local-attachment-storage-acceptance.json)

## WebKit 静态链接与干净 Docker（2026-12-04）

WebKit 与 Chromium 通过真实 Auth 和独立网关验证静态私聊链接。两名参与者从同一地址恢复原消息和已读，第三账号的链接访问被拒绝。两个引擎在干净 Docker 环境各通过两轮三账号登录、联系人资料查询、私聊送达和退出回收。完整功能矩阵及 Safari 真机继续跟踪。 [双引擎真实链路与 Docker 回执](evidence/local-web-dual-engine-docker.json)

## 真实私聊链接与宿主限流（2026-12-04）

Chromium 通过已有静态产物和本地独立网关验证私聊链接。双方直接访问同一地址并复登后恢复原消息，保留大于 JavaScript 安全整数范围的序号与真实已读。第三个无会话权限的账号可正常登录，打开此链接时收到拒绝。实测发现宿主原有共享配额会让周期核验阻塞后续登录，现已分开限制。标准网页回复发送仍依赖新版 WASM，2.2 继续跟踪。 [会话链接真实验收回执](evidence/local-web-conversation-link-live.json)

## 浏览器身份与跨账号隔离（2026-12-04）

复用运行中的带标签回环 PostgreSQL 和 Redis，真实 Chromium 验证同一设备切换账号后，历史、草稿和原账号的耐久发件箱均保持隔离，复登原账号才恢复其待发消息。双引擎受控附件用例验证撤销时关闭预览并立即废弃旧 Blob 地址，另一账号在同一浏览器页登录后仍无法读取。结合当前设备身份、证明、撤销及多标签复测，2.1 已结项。 [身份与缓存隔离结项回执](evidence/local-web-identity-scope-acceptance.json)

## 聊天记录区附件拖放（2026-12-04）

文件可拖到当前会话的聊天记录或输入区。拖入时显示「松开放入文件」，离开时撤下提示，放下后进入当前待发送队列。继续沿用已有附件上传和确认流程，发送前保留草稿。两端浏览器用受控 SDK 验证文件入队、说明及确认回读。真实网关上传继续按新版 WASM 的能力跟踪。 [聊天区拖放回执](evidence/local-web-attachment-history-drop.json)

## WebKit 真实 Auth 与 Wire2（2026-12-04）

同一验收入口显式选择 Playwright WebKit 或 Chromium。两个引擎分别通过设备授权在线撤销和首次入场撤销。已核对设备有效期、用户名搜索及资料、中文双向消息、双方已读、原 WSS 关闭、对方继续在线及手动复登后的历史。验证使用现有冻结 WASM 和回环独立网关，两个引擎的兼容套件也各通过 34 项。完整 Docker 功能矩阵、Safari 真机和新版 WASM 能力继续跟踪。 [双引擎真实链路回执](evidence/local-web-real-auth-compatibility.json)

原生 Chromium 补测通过三账号登录、Wire2 作用域、搜索、登出及多标签场景共 8 项。该轮跨账号发件箱复跑因磁盘余量在启动前停止，后续已复用固定二进制完成。 [身份与缓存隔离结项回执](evidence/local-web-identity-scope-acceptance.json)

## 私聊联系人资料（2026-12-04）

私聊标题栏头像可打开联系人资料。通过现有 SDK 读取昵称和用户名，关闭后焦点回到头像并保留草稿。会话代次隔离迟到的结果和失败。Chromium 和 WebKit 兼容套件各通过 34 项，真实 Chromium、Auth 与独立 Wire2 网关复核对方昵称、注册用户名及当前设备授权。独立 Docker 环境两轮各用三个新账号验证登录、资料及私聊送达，退出后回收本轮资源。在线状态和其他设备管理继续验收。 [联系人资料回执](evidence/local-web-contact-profile.json)

## 会话链接与登录后恢复（2026-12-04）

已确认的会话可通过稳定链接打开。当前账号完成 Auth 和设备确认后，从自己的会话页定位链接，再用普通历史读取合同校验访问权限。Chromium 和 WebKit 验证直接访问、刷新复登、窄屏返回、浏览器前进和后退以及跨账号拒绝。普通群失权和取消由 SDK 合同覆盖。真实网关和干净 Docker 的浏览器联验继续跟踪。 [会话链接回执](evidence/local-web-conversation-links.json)

## 附件媒体预览（2026-12-04）

附件图片及浏览器支持的音视频使用独立预览对话框。窄屏键盘进入预览后聚焦关闭按钮，Esc 返回原附件按钮，保留当前聊天和草稿。返回窄屏列表时取消在途附件读取。关闭后撤销预览 URL，HTML 继续作为普通附件保存。验收使用真实浏览器及受控 SDK，真实授权附件读取仍需新版 WASM。 [附件预览回执](evidence/local-attachment-preview-dialog.json)

## 独立客户端静态分发（2026-12-04）

Vite 使用打包图生成 npm 许可清单，按依赖版本补齐 Astryx Core 与 StyleX 的上游许可证文件。独立构建确认清单及静态服务读取，并检查运行产物中的 Telegram 特征。复核本机 tweb 快照摘要，继续使用已有 WASM。冻结 WASM 的依赖归属材料及完整附件链路继续跟踪。 [分发验收回执](evidence/local-web-distribution.json)

## Docker 验收运行期磁盘检查（2026-12-04）

复用本地 Linux 镜像和当前静态产物运行 Chromium。首轮完成后，下一轮在预检时遇到空间不足。构建与运行入口已共用持续容量检查，受控 CLI 复现 21 GiB 启动后降到 19 GiB，验证退出代码、失败回执和仅移除本轮 Compose 资源。实际整套 Chromium 与 WebKit 验收继续等待磁盘和对应 SDK。 [运行期磁盘检查回执](evidence/local-docker-storage-guard.json)

## 聊天工作区可访问性（2026-12-04）

窄屏打开会话时焦点落在会话标题，返回列表恢复到同一会话行，键盘往返保留草稿。聊天界面保留连接状态与已载入会话的未读数播报区域，更新时保持原输入焦点。Chromium 与 WebKit 通过受控 SDK 的键盘和 ARIA 检查。实际读屏音频、真机输入及完整交付审查仍待验收。 [可访问性回执](evidence/local-web-chat-accessibility.json)

## 浏览器音视频中继（2026-12-04）

新增浏览器媒体实现和可独立运行的 Coturn 验收。Chromium 及 WebKit 的两个连接均选中 relay/relay，接收音频和视频 RTP 字节，挂断后关闭连接并释放输入轨道。两浏览器均验证过期凭据、提前 ICE 和直连候选拒绝。现有 Web WASM 缺少 P2P 入口，验证通过测试页交换信令。真实 Wire2 信令、设备授权、离线邮箱及产品通话入口继续跟踪。 [中继回执](evidence/local-web-call-relay.json)

## 当前账号与浏览器设备（2026-12-04）

侧栏提供账号与设备面板，显示经授权取得的昵称、用户名及当前设备的有效期。重新核验复用当前 Auth 会话合同。当前账号或设备变化时关闭工作区并返回登录。 [当前设备回执](evidence/local-web-current-device.json)

## 普通群回复（2026-12-04）

群时间线可对当前消息选择回复，草稿跟随原群及完整目标位置。原生和 WASM 源码复用既有出站队列。Chromium、WebKit 通过受控 SDK 验证键盘操作和完整标识。 [群回复回执](evidence/local-web-group-reply.json)

## 已登录页面的桌面消息通知（2026-12-04）

账号可在侧栏主动开启桌面通知。后台标签保持当前 Wire2 连接时，浏览器只显示通用标题，点击复核当前权限后打开会话。消息全宽标识、退出清理和跨账号开关隔离有测试。关闭页面后的 Web Push 投递仍待验收。 [通知回执](evidence/local-web-notifications.json)

## 独立群聊验收入口（2026-12-04）

`start:acceptance --group` 启动独立 Auth、Wire2 和网页，为 Alice、Bob、Carol 打开三个预填登录窗口。原生探针通过真实接口建群、发消息、移除和重新邀请，校验连续在线与离线补齐，以及重入历史边界。公开命令连续使用两套数据，三账号均经 Chromium 登录。Ctrl+C 回收本轮账号文件、数据库、服务角色和 Redis 前缀。真实网页群聊读写需要新版 WASM。 [群聊入口回执](evidence/local-group-acceptance-entry.json)

## 网页群成员面板（2026-12-04）

群页面可显示当前名单和角色，按权限提供邀请、移除和管理员调整。用户确认后保存原始操作，名单覆盖回执后结束待确认状态。受控 Chromium、WebKit 验证邀请、移除及失权后关闭面板。真实三账号 Auth/WSS 验证名单状态传播、离群读写拒绝及重入历史边界。真实浏览器提交待新版 WASM。 [群成员回执](evidence/local-web-group-roster.json)

## 网页建群（2026-12-04）

群创建使用现有共享 Wire2 方法。用户按用户名或昵称选择经过核验的初始成员，浏览器先保存原请求，再提交同一个操作。收到群回执后重新验证成员资格和群历史。Chromium 和 WebKit 用受控端口实测重载、重试和账号隔离。真实三账号 Auth、WSS 和 PostgreSQL 核对大于 JavaScript 安全整数范围的群标识、原群回执及变更冲突，只有一个群和一条回执。真实浏览器提交待新版 WASM。 [网页建群回执](evidence/local-web-group-creation.json)

## 消息回应（2026-12-04）

私聊和普通群可对当前可见的消息添加或移除七种表情回应。权威计数、账号选择及最后移除后的空列表都有各自的提交位置。SDK 合并历史时独立保持回应、回复和编辑位置，已撤回的消息进入终态。真实 Auth 和 WSS 已验证私聊离线队列重连、两端缓存收敛及现有 Chromium 包的冷启动历史。Chromium 和 WebKit 的受控入口通过键盘、拒绝重试和权威计数验收。WASM 构建继续暂停，真实网页提交待新版联验。 [消息回应回执](evidence/local-message-reaction.json)

## 网页撤回入口（2026-12-04）

私聊和普通群的原作者可打开确认框，确认后通过原有发件箱提交撤回。取消保留原文和普通草稿。队列结果不确定时复用 UUIDv7，已确认拒绝后重新提交单独的操作。收到服务端回执后，网页继续等待历史显示撤回占位。Chromium 和 WebKit 经受控端口验证了完整交互，原生离线队列经真实 Auth 和 WSS 验证恢复。网页写入和已打开的冻结缓存仍待联验，WASM 构建继续暂停。 [网页撤回回执](evidence/local-web-compose-retraction.json)

## 规范撤回（2026-12-04）

独立网关允许私聊与普通群原作者撤回明文消息。数据库原行和位置保持稳定，原正文、编辑和附件引用被替换为安全占位。真实联验验证原生设备实时接收，补差从撤回前的位置读取时仅返回安全占位。MinIO 继续授权仍可见的独立转发，所有消息引用撤回后禁止后续下载。冻结 Chromium 的全新设备通过历史回读。 [撤回回执](evidence/local-message-retraction.json)

## 网页文本编辑入口（2026-12-04）

私聊与普通群可编辑自己的已提交文本，操作与普通草稿、回复和附件分开。WASM 源码以独立 UUIDv7 队列项提交完整原消息标识。网页按提交位置等待权威版本，失败时可继续修改原输入。真实 Auth/WSS 验证原生发件箱在断开时保存编辑、重开后提交和重复取回相同回执。Chromium 与 WebKit 通过受控 SDK 覆盖键盘保存和取消、服务端拒绝、成功回读及草稿保留。已生成 WASM 沿用原版，真实网页写入还需新版联验。 [网页编辑联验](evidence/local-web-compose-text-edit.json)

## 规范文本编辑（2026-12-04）

私聊和普通群的原作者可提交文本编辑。真实 Auth、WSS 和 PostgreSQL 验证完整消息标识、拒绝非作者、同键重试、原生实时更新及群成员的历史区间。原消息位置和时间保持不变，搜索使用新正文。现有 Chromium 包在复登后显示修改及「已编辑」，后续普通消息仍实时到达。撤回和回应继续实施，WASM 构建继续暂停。 [文本编辑回执](evidence/local-message-text-edit.json)

## 规范消息转发（2026-12-04）

私聊和普通群可通过规范 `messages.send` 转发已提交的消息。真实 Auth、WSS、PostgreSQL 和 MinIO 确认了原文归属、受保护和不可见消息拒绝、单条重试回执、附件权限及对象复用。原生 SDK 在线收到转发附件，冻结 Chromium 在线收到正文并在同设备复登后回读附件。Chromium 和 WebKit 通过受控 SDK 端口验证按用户名选会话、隐藏作者、移除附言和保留草稿。真实网页发起及网页端实时接收转发附件需使用新 WASM 联验。 [消息转发回执](evidence/local-message-forward.json)

## 手动标记未读（2026-12-04）

独立网关在现有私聊及普通群支持手动标记及清除。真实 Auth 和 WSS 验证同账号另一台设备在线同步、离线取消恢复、重复提交不增加 SEQ、第三账号和已移除成员被拒绝。Chromium 使用冻结 WASM 验证原有标记、当前标记和复登，已读回执推进数字未读，与手动标记独立。Chromium 和 WebKit 的受控 SDK 端口已验证网页写操作。该操作的真实网页到网关联验继续等待新 WASM。 [手动未读回执](evidence/local-dialog-unread.json)

## 会话内消息搜索（2026-12-04）

独立网关使用当前会话的可见历史搜索正文和附件说明。真实 Auth 和 WSS 验证了两位私聊参与者和第三账号的隔离、关键词字面匹配、完整序号分页，以及群成员被移除和重新加入时的可见范围。窄屏 Chromium 和 WebKit 通过受控 SDK 端口验证空页续查、键盘定位、返回最新和草稿保留。冻结 WASM 的入口显示版本限制，真实网页搜索继续等待新包。任务 3.3 保持进行中。 [消息搜索回执](evidence/local-message-search.json)

## 私聊会话置顶（2026-12-04）

独立网关与宿主共用规范私聊置顶事务。真实三账号 Auth/WSS 联验验证同账号双设备的置顶顺序和离线取消恢复，其他账号不受影响。Chromium 使用现有 WASM 读到置顶并在同设备复登后恢复。窄屏 Chromium 和 WebKit 通过受控 SDK 接口验证键盘操作和置顶顺序。网页直接提交需等待新 WASM，任务 3.3 继续实施。 [私聊置顶回执](evidence/local-private-dialog-pin.json)

## 私聊输入状态（2026-12-04）

私聊输入状态接入 Web 和实例级 SDK。真实 Auth/WSS 的三个原生账号验证收件方按顺序收到开始和取消，第三账号未收到事件，收件方的 PTS、QTS 和 SEQ 保持原值。窄屏 Chromium、WebKit 的受控接口验收通过。真实双账号浏览器已走完登录和打开私聊，当前冻结的 WASM 在接收提示时超时。任务 3.3 继续实施。 [验收回执](evidence/local-private-typing.json)

## 独立 Docker 验收栈（2026-12-04）

完成回环 Compose 配置和 Linux 构建、启动入口。修复了镜像编译文件、Auth 初始化命令、语言资源、可写存储目录和退出保持。完整镜像连续两轮启动，分别生成三名新账号，真实浏览器验证私聊中文消息送达。两轮均回收容器、网络、卷和账号资料。公开命令的终端 Ctrl+C 另行验证通过。附件历史和八个对象摘要仍以此前 Docker 依赖配合宿主机程序的验收为依据。 [Docker 验收回执](evidence/local-docker-acceptance-stack.json)

## 本地附件验收入口（2026-12-04）

新增 `start:acceptance --attachments`。入口为该轮分配隔离数据库和专用桶，通过真实 Auth 和 WSS 在私聊和群聊各准备四类附件。启动回执包含八个收件摘要、会话类别、群 ID、第三账号拒绝次数和账号文件位置，关闭后回收该轮资源。现有生成包验证私聊历史回读，完整网页上传、接收和下载继续等待新 WASM 验收。 [附件启动验收回执](evidence/local-attachment-acceptance-entry.json)

公开命令连续启动两轮，分别创建不同的桶。两次都以真实浏览器账号读取四个私聊附件。关闭后，本轮 MinIO 桶、数据库、服务角色、Redis 前缀和临时资料完成回收。

## 网页单对象预签名直传（2026-12-04）

Web Auth 宿主公布受信上传源，浏览器将大于 256 KiB 的文件 PUT 到网关签发的暂存地址。网关校验大小及摘要后，SDK 返回文件引用。Chromium 和 WebKit 均验证首次 PUT 回执丢失后的条件重试保留同一文件 ID，收件人核对 320,032 字节及 SHA-256。现有 WASM 保留，联验使用原生 SDK 获取和确认授权，再调用网页实际 PUT 路径。 [网页直传回执](evidence/local-web-direct-attachment.json)

## 附件发送队列（2026-12-04）

输入栏接入选取、粘贴、拖入、上传进度、取消和失败重试。已确认对象和原 UUIDv7 在提交失败后继续复用。同一账号切换会话时保留草稿归属。网页现有生成包仍沿用已验收版本，需恢复 WASM 后联验真实上传。 [附件发送回执](evidence/local-attachment-send.json)

原生真实 WSS 验证普通上传、代理分片续传、发件箱重开后保留同一回执以及数据库只有一条已提交消息。Chromium 和 WebKit 通过带测试 SDK 接口的窄屏文件选择及拖入。Web 单测 155 项，Chromium 兼容 13 项，原生 SDK 回归 937 项通过。

## 附件预览和下载（2026-12-04）

浏览器端接入可取消的附件读取。图片可以按需预览，音视频控件遵从浏览器的格式支持，普通文件保持二进制下载。页面根据 WASM 导出显示附件操作。新 WASM 构建及真实浏览器授权读取继续暂停，4.3 和 4.4 保持待验收。 [附件读取回执](evidence/local-attachment-read.json)

原生收件方经真实 WSS 读取私聊和普通群的八个附件，另验证 524,320 字节的代理分片对象和 320,032 字节的预签名直传对象。原生 SDK 回归 935 项通过，Web 单测 153 项通过，Chromium 兼容 12 项及 WebKit 附件交互 1 项通过。

## 附件历史展示与规范同步（2026-12-04）

聊天记录识别图片、视频、音频和文件，显示文件名、大小及媒体附言。Chromium 沿用生成 WASM 从新设备历史及同设备窄屏复登读取四类私聊附件。主动内容只显示文件信息。

原生真实 Auth、Noise、WSS、PostgreSQL 和 MinIO 联验覆盖私聊及普通群共八次上传、消息提交与授权下载，实际文件摘要一致，第三账号下载均被拒绝。共享 SDK 修复附件导致差分拒绝的问题，原生收件方同步后在两种会话各保留四条消息。浏览器实时附件更新需要打包修复后的 WASM，新的 WASM 构建继续暂停。 [附件接收回执](evidence/local-received-media.json)

## 单对象预签名直传（2026-12-04）

独立网关通过显式配置启用共享 `file.presignedUpload` 与 `file.confirmUpload`。签名绑定短期暂存对象、长度、校验值和禁止覆盖条件。确认按上传者校验并读取正式对象，暂存路径由后台回收。

真实 Auth、Noise 与 WSS 完成授权、确认和消息提交。Chromium 从 Web 应用源跨域 PUT 320,032 字节到 MinIO，收件方完整核对下载字节与摘要。后台回收暂存对象后，已提交消息引用的正式附件仍在。受限实库覆盖过期、缺失签名头、正文和路径篡改、重复 PUT、其他账号确认、ETag 和确认重放。生产桶 CORS 与生命周期、预签名分片和浏览器应用界面继续验收。 [直传验收回执](evidence/local-attachment-direct-upload.json)

## 独立网关代理分片上传（2026-12-03）

独立网关已接通分片初始化、上传、完成和取消。独立客户端初始化时提交目标会话和整文件 SHA-256。PostgreSQL 保存暂存分片，私有 S3 保存确认后的完整对象。代理分片为 256 KiB，单对象最大 32 MiB。

真实 Auth、Noise 和 WSS 连接验证上传首片后替换文件连接，续传 524,320 字节，接收方按范围恢复并验算全文摘要。受限 PostgreSQL 67 项及 MinIO 合同通过，覆盖跨账号请求、冲突分片、取消、缺片、摘要错误与过期释放。 [分片验收回执](evidence/local-attachment-multipart.json)

## 过期附件回收（2026-12-03）

独立网关自动回收过期且未被消息引用的代理对象。确认、消息发送和回收使用同一目录行锁协调，存储删除失败时保留记录。迁移 0148 保留既有回执，新上传的对象 UUID 与重试键独立。

受限 PostgreSQL 67 项通过，独立 MinIO 附件合同和实际 Auth、Noise、WSS 后台回收各 1 项通过。两次真实上传均已过期，PostgreSQL 和 MinIO 均只移除未发送对象，保留已发送对象。 [暂存回收回执](evidence/local-attachment-expiry-reclaim.json)

## 小文件代理上传与下载（2026-12-03）

独立网关按显式私有 S3 配置启用共享文件 RPC。上传按租户、宿主、上传者、会话及逻辑上传键保留预期对象摘要。对象写入成功而确认丢失时，重试会读取并核对已存在的对象。下载依当前消息授权支持全文或字节范围。

真实 Auth、Noise、WSS、PostgreSQL 和 MinIO 的两账号私聊验收通过，上传大小达到 256 KiB，收件方的完整 SHA-256 与包含端点的范围字节一致。迁移 0147 已验证安装和回滚，旧版 V5 RPC 回归通过。新的 WASM 构建保持暂停。 [对象传输回执](evidence/local-attachment-proxy-transfer.json)

## 附件消息授权（2026-12-03）

规范私聊和普通群的消息事务可绑定当前发送者在同一会话下已确认的附件。消息保存由存储记录提供的大小、类型和文件名，重放返回原回执。迁移 0146 加入对象目录、作用域外键和暂存索引。

受限 PostgreSQL **67/67**。附件合同覆盖未确认、过期、不同上传者和不同会话的发送拒绝，租户与宿主隔离，群成员重入区间，以及图片、视频、音频和文件各自的群发送权限。迁移安装、空库回滚与重新应用通过，存在暂存对象时回滚被拒绝。对象存储上传下载、范围读、对象回收和浏览器附件体验继续实施，4.1 至 4.4 保持未完成。 [附件消息授权回执](evidence/local-attachment-message-access.json)

原生 IM 库 **924 通过、5 项原有忽略**，网关单测 **5/5**，共享文件协议 **4/4**，真实 Chromium 私聊回归 **5/5**。严格 Clippy 在未改动的依赖与库代码报告基线诊断。迁移锁、OpenSpec 严格校验和差异检查通过，沿用已生成的 WASM。

## 邮箱验证码登录（2026-12-03）

登录页可以直接使用邮箱验证码。真实 Chromium 验证连续五次密码错误后，正确密码触发 Auth 1104，沿用当前设备证明收取和消费验证码，随后连通 Wire2 并显示同一账号的用户名。同期邮箱注册、密码复登和新账号可搜索回归通过。

受限 PostgreSQL 原生 Auth **18/18**、回环 SMTP **5/5**、宿主 **10/10**、Web 单测 **145/145**。静态构建、迁移锁与 OpenSpec 严格校验通过，沿用已生成的 WASM。正式环境 SMTP 与短信仍待验收，任务总计 **4/19**。 [验证码登录回执](evidence/local-native-login-otp.json)

## 本机磁盘清理（2026-12-03）

清理前 Data 卷约有 77 GiB 可用。检查进程、打开句柄、目录所有者和规范路径后，清理旧 pnpm v10 存储、Gradle 生成的 API JAR，以及闲置的 Android 和 Chromium 临时验收缓存，合计约 2.5 GiB。其他构建并行写盘，清理后实测约 74 GiB 可用。Docker 29.7.2 正常响应。

iOS 27.2 只有一台已启动的模拟器。唯一的 Android 模拟器当天使用过，本轮均保留。开发工作目录、Docker 数据与 WASM 包保留。

## 注册验证码邮件派发

原生 `mail_sender` 读取已提交的注册验证码邮件任务，使用模板和稳定的邮件标识发往配置的 SMTP，只有收到接受回执才记为已发送。已发、过期和永久失败状态均清除队列中的验证码明文。受限 PostgreSQL 与回环 SMTP 验证实际收件和 worker 入口，并补跑原生身份与 outbox 回归，共 **23/23**。正式环境的 SMTP 投递和短信待完成。 [邮件派发回执](evidence/local-native-registration-mail.json)

## 浏览器邮箱注册

登录页新增邮箱注册、验证码确认、重发和返回登录。登记验证码后继续持有设备租约，验证码错误可以重试，完成或取消按会话生命周期接管或释放。真实 Chromium 验证注册、连接 Wire2、退出复登与另一账号按随机 16 位用户名找到新用户。此阶段测试验证码来自隔离库的 Notify 队列。 [浏览器注册回执](evidence/local-browser-registration.json)

## 原生邮箱注册

既有 OAuth 目录的 `native:otp` 与 `native:register` 已挂载。Auth 在受限租户事务内保存验证码并写入 Notify 邮件队列，注册消费验证码、创建账号、绑定设备及当前会话，并返回数据库分配的 16 位随机用户名。同源宿主和浏览器适配器复用原有设备签名证明。

受限 PostgreSQL 合同 **13/13**、宿主 **8/8**、Web **140/140**，TypeScript 和静态构建通过。此阶段的邮件通道验证到 Notify 队列。WASM 继续使用已生成的旧包。 [注册合同回执](evidence/local-native-registration.json)

## 私聊回复

- SDK 源码通过同一耐久发件箱提交私聊回复，保留完整目标序号。Web 源码按会话保存引用和正文，可取消引用或从明确拒绝后的消息恢复草稿。原生 SDK 库 **1140 通过，0 失败，7 项原有忽略**，Web 单测 **139/139**。
- 真实网关收到原生耐久回复。重开 SQLite 发件箱后原 UUID 保留原回执，改目标返回 409。旧 WASM 浏览器收到回复、定位原消息并回传已读，既有私聊和发件箱回归 **7/7**。当前暂停新的 WASM 构建，浏览器使用新发送接口的双账号验收继续追踪在 2.2。 [私聊回复回执](evidence/local-private-reply.json)

## 浏览器私聊断线恢复

- 现有 Auth 设备绑定下重新建立 Wire2，仅在 SDK 完成同步并确认仍为同应用、账号与设备后交接消息端口。断线期间保留工作区、已展示缓存和草稿，桌面侧栏及窄屏会话顶栏均播报重连。
- 真实 Chromium 私聊和发件箱 **7/7**。同页补齐离线消息，随后接收实时消息；再次断线并刷新后使用原设备完成恢复。最终六条消息的实际序号是 `9007199254741001` 至 `9007199254741006`，无重复，发送端收到真实已读。确认丢失后重放、刷新和跨账号队列隔离均通过。前端单测 **136/136**，TypeScript 与静态应用构建通过。 [私聊重连回执](evidence/local-private-reconnect.json)
- 身份复验通过 **11/11**，包括真实首次 Auth 复核前的撤销、在线撤销、密码错误、多标签互斥及同设备跨账号历史、草稿和发件箱隔离。2.1 的用户注册与 OTP 宿主装配仍在范围内。 [浏览器身份验收回执](evidence/local-browser-identity-acceptance.json)

## 独立私聊验收入口

- 公开 `start:acceptance` 命令在本地连续启动两次。两个可见窗口填入本次账号。同时在真实 Chromium 上用新生成的三个账号登录，Alice/Bob 双向发送中文并取得真实已读。重启生成新的凭据，历史为空。 [本地启动与端口回执](evidence/local-private-acceptance-entry.json)
- Ctrl+C 完成自有进程、临时数据库、角色、凭据目录和 Redis 前缀回收，其他 Redis 前缀仍可读。运行合同 **10/10**，磁盘预检 **5/5**，真实私聊及持久发件箱 **6/6**，TypeScript 和静态前端构建通过。复用已有 WASM，完整 Docker 栈、回复发送和群聊继续逐项验收。

## 已有私聊缓存的设备发现已有群

- Wire2 协商普通群发现模式。旧私聊快照已完成或留有续页时均从第一页补扫，私聊缓存保留，SQLite 重开后使用同模式的已提交游标继续。原生 SDK **1139 通过，0 失败，7 项原有忽略**。
- 真实三账号 Auth/WSS 探针验证新设备和带私聊检查点的设备在首条群消息前发现已有群。受限 PostgreSQL 与 Noise **63/63**。真实浏览器群会话、成员操作和生成包验收继续实施。 [升级设备群发现检查点](evidence/local-upgraded-device-group-discovery.json)
- 原 WASM 的真实 Chromium 私聊回归 **4/4**，覆盖中文双向收发及已读、直接搜用户、历史分页和移动键盘。移动键盘首轮超时，固定模拟前的滚动位置后，单独及全套复跑均通过。

## 新设备发现已有群

- 新 SDK 在首次 `messages.getDialogs` 请求中显式启用群发现，账户同步基线之前已经发生的邀请也能补齐。独立网关在同一快照按应用、活动宿主用户、当前名册和开放成员区间分页。普通群发现项可代表尚无消息的群。
- SDK 按类型处理同号用户和群，保留比发现页更新的移除状态。群资料和历史继续走当前授权查读。旧客户端省略该选项时保持私聊分页。受限 PostgreSQL 与 Noise 网关 **63/63**，原生 SDK **1138 通过，0 失败，7 项原有忽略**。真实新绑定设备已在首条群消息前发现已有群。 [新设备群发现检查点](evidence/local-cold-device-group-discovery.json)

## 群会话入口与实时刷新

- SDK 从已核验的邀请状态投影空群会话，原生序号保留完整精度。独立 Web 的 `MessagingClient` 绑定源码已接入群资料查询、历史和发信，Web 端共用消息列表、滚动分页与发件箱。
- Web 用独立的群引用隔离同号联系人。群撤权时清除活动内容并丢弃迟到页，窄屏返回会话列表。Web 组件与服务 **133/133**，原生 SDK **1137 通过，0 失败，7 项原有忽略**。真实原生被邀请端在首条消息前已看到空群。旧 WASM 的私聊浏览器回归 **4/4**。 [Web 群会话检查点](evidence/local-web-group-dialog.json)

## 应用群历史与真实群消息联验

- 应用会话可读取普通群历史。每页由独立网关复核当前成员区间，SDK 校验完整序号、消息归属和分页锚点。成员状态或原连接在请求期间发生变化时，丢弃旧响应。Web 绑定源码接受 `chat:<id>`，保留既有的字符串位置合同。
- 三个临时账号通过真实 Auth、Noise 和独立网关收发。在线对端收到首条消息，断线对端重连后补齐三条。移除后的同设备读取返回 404。重新邀请后，历史及以离群消息为锚点的邻近页只返回原授权区间与重入后的消息。浏览器群会话入口、订阅和新 WASM 验收仍待完成。 [应用群历史检查点](evidence/local-app-group-history.json)

## SDK 群消息在线和补拉

- Wire2 账户更新按普通群和私聊各自的类型写入。群实时和差量保留完整会话序号及账户 PTS，同一事务写入消息、精确信封和游标。SQLite v010 保留原私聊和覆盖区间，为普通群启用独立键空间。
- 成员移除清理群消息及空洞，阻止迟到旧推送发布正文。账户重建清理已有群投影。本阶段原生 SDK 全量库测试 **1134 通过，0 失败，7 项原有忽略**。 [群同步检查点](evidence/local-sdk-group-timeline.json)

## 普通群发送与账户补拉

- 独立网关的 `messages.send` 支持 PLAIN 普通群。锁定当前成员区间并筛选接收者后，在同一事务保存消息、独立群 PTS、原发送回执和各成员的账户更新。重试返回首次回执，移除成员不再接收新消息或发送。
- 补拉既有账户 PTS 时复核群资格和原消息区间。已移除成员遇到无法再授权的旧消息时走游标重建，响应不含群正文。受限 PostgreSQL 与 Noise 装配 **62/62**。现有浏览器 WASM 仍使用旧解码器，真实跨浏览器群收发继续实施。 [群发送回执](evidence/local-group-envelope-send.json)
- 同一新版网关和原 WASM 的实际双账号私聊回归 **4/4**，含中文收发与对端已读、联系人登出后仍可发现、移动输入与翻页锚点。浏览器回复发送仍待接线。

## 普通群历史

- 独立网关的 `messages.getHistory` 已接受普通群引用。受限 PostgreSQL 在同一快照核验当前有效成员资格，并用成员区间过滤历史。重新入群保留原授权期间的消息，离群间隙继续不可见。结果以完整会话序号分页，无可见消息时返回空页。
- PostgreSQL 与 Noise 装配 **61/61**，独立 SQL 夹具覆盖离群、重新入群、账号失效、其他应用、可见页头及邻近分页。后续发送与账户补拉见上方检查点。 [群历史回执](evidence/local-group-envelope-history.json)

## 规范群消息存储

- IM 0145 扩展现有消息信封表，支持同租户、同应用的普通群引用和 PLAIN 群消息。群 PTS 独立于用于分页的会话序号。已有私聊行保留，存在群数据时降级会回滚。
- 在实际受限 PostgreSQL 角色下，0144 基线拒绝群引用，应用 0145 后通过群和私聊约束、跨应用引用及降级合同。启用 0145 的迁移器已用于群历史装配复验。 [群消息存储回执](evidence/local-group-envelope-storage.json)

## 原生 SDK 角色队列

- 提升和撤销进入现有原生群操作队列。SQLite 版本 2 保留旧队列的顺序、原请求和结果，待确认角色操作在重开后按原字节发送。旧成功回执只用于确认原请求，展示使用当前名册。
- 正常 Cargo 首先观察到新用例在占位函数失败，原有 19 项通过。实现后隔离 Rust 和完整 SDK Cargo 的队列合同各 **20/20**，SQLite 验证了旧版事务升级和无法确认的响应保留。真实 Auth/WSS 与浏览器角色入口继续实施。 [SDK 角色回执](evidence/local-sdk-group-role-queue.json)

## 独立网关群角色

- 独立网关已接入 `messages.editChatAdmin`。请求带稳定操作 UUID，响应含原始群引用、变更标记及完整名册版本。首个提交成功后才尝试发布账户状态，重试原操作只返回原回执。
- PostgreSQL 与 Noise 网关装配 **60/60**，独立进程 RPC 策略 **5/5**。实际 Auth/WSS 跨账号传播及浏览器操作继续实施。原生角色入口见上方增量。 [角色网关回执](evidence/local-group-admin-gateway.json)

## 私聊会话列表续页

- 窄屏及桌面会话列表可以按 SDK 返回的原始偏移继续加载。筛选后当前页为空时仍可继续；多次触发合并，同步刷新保留已经展开的范围，失败时在列表原地重试。
- Web 单测 **129/129**，Chromium 和 WebKit 各 **11/11**，静态构建通过。真实浏览器使用 SDK 端口夹具验证窄屏续页和打开会话。真实多账号 Auth/WSS 及整体 2.2 继续验收。 [会话续页回执](evidence/local-web-im-dialog-pages.json)

## 群角色共享存储

- 群主可提升或撤销当前成员的管理员角色。提升授予邀请和移除普通成员的权限，同一角色的重复设置保留既有自定义掩码。实际变更一并提交名册版本、全体成员的账户状态和稳定回执。跨设备重放原提升回执时，已经撤销的管理员权限保持撤销。
- PostgreSQL/Noise 合同 **59/59**，其中群角色用例使用三个夹具账号和受限数据库角色。0144 迁移独立验证了原约束拒绝新回执、迁移后写入以及禁止有损降级。 [群角色存储回执](evidence/local-group-admin-storage.json)

## 原生 SDK 耐久移除

- 原生移除与建群和邀请使用同一 SQLite 队列，提供 `AppImSession::queue_group_removal` 与 `group_removal_status`。旧队列在事务中升级，保留原请求、顺序、已确认回执及拒绝结果。
- 第一轮正常 Cargo 测试在新移除占位实现处观察到 **17 通过 / 1 失败**。源码修改后，最终正常 Cargo SQLite/传输合同 **19/19**。其中新用例覆盖确认丢失后重开数据库同字节重放、完整名册版本及旧邀请队列升级。新 WASM 构建仍暂停，真实 Auth/WSS 移除、浏览器入口、角色及群消息继续验收。 [耐久移除回执](evidence/local-sdk-durable-group-removal.json)

## 初次显示聊天前确认 Auth

- Wire2 确认作用域后，页面先用现有 Auth 只读接口核对原生账号绑定，再开放聊天。明确撤销将关闭 SDK、清除页面会话并释放设备租约；临时查询失败允许连接重试，退出后的迟到结果不会打开聊天。
- Web 单测 **125/125**，宿主合同 **7/7**，Chromium 与 WebKit 各 **10/10**。初始撤销场景运行了真实浏览器页面及设备密钥流程，Auth HTTP 和 Wire2 SDK 使用夹具。实际多账号 Auth/WSS 回归仍待执行，2.1 保持未完成。 [初始授权回执](evidence/local-web-im-initial-authorization.json)

## 恢复被拒绝的私聊消息

- SDK 返回明确拒绝后，原文和失败原因留在原会话。点击“编辑重发”取回空草稿并聚焦输入框，下一次显式发送才会生成新 ID。回执迟到、切换会话及已有草稿均有边界测试。未确认消息仍由 SDK 以原 ID 重试。
- Web 单测 **122/122**，Chromium 及 WebKit 各 **9/9**，静态构建通过。浏览器键盘恢复使用 SDK 夹具。真实服务端拒绝、多账号恢复及完整断线补拉继续验收，2.3 仍未完成。 [发件箱验收回执](evidence/local-private-send-rejection.json)

## WebKit 键盘兼容

- WebKit 27.2 上普通 Tab 会跳过登录壳和聊天页的会话跳转链接。复现真实浏览器失败后，在两个页面显式设置 `tabIndex=0`。键盘激活移交焦点，窄屏返回会话列表并保留草稿。
- WebKit 与 Chromium 各通过 **8/8**，覆盖登录壳键盘和窄屏、设备密钥恢复及双标签、现有 WASM、SDK 夹具上的聊天与引用定位。Web 单测 **120/120**，静态构建通过。见 [浏览器兼容回执](evidence/local-browser-keyboard-compatibility.json)。干净 Docker 和真实 Auth/WSS 的浏览器全链路仍待验收，5.3 保持未完成。

## 直接搜索联系人

- 移除前端会话服务内部残留的联系码路径。按用户名或昵称选中用户后，以当前应用授权再次确认完整用户 ID，再打开会话。用例先观察到旧格式进入资料查询，修复后在资料和历史请求前拒绝。
- Web 完整单测 **119/119**，TypeScript 与静态构建通过，现有 WASM 产物复用。该总数移除了 14 个旧联系码格式测试，原有会话竞态和完整 ID 等测试改走现用入口。
- Chromium **2/2**，在注入 SDK 端口的移动界面验证按昵称搜索并打开聊天，继续验证键盘定位原消息。静态壳额外验证窄屏和无外部请求。见 [直接联系人回执](evidence/local-direct-contact.json)。本次真实 Auth/WSS 联验尚待执行。

## 附件选择粘贴

- tweb 参考附件选择组件在取得可读 File 后才取消浏览器默认粘贴。运行期先观察到剪贴板文件描述取不到内容时仍取消默认事件，修复后两种路径分别验证。Web 全量 **120/120**，静态构建通过。见 [组件回执](evidence/local-attachment-paste.json)。上传宿主和独立会话收发仍待接入。

## 原生成员移除与重入

- IM 0142 允许在同一群消息位置结束旧区间后开立新区间。隔离 PostgreSQL 在 0141 上观察到 23505，应用 0142 后验证历史排序、开放区间唯一性、RLS 和降级保护。
- IM 0143 与共享 Rust 稳定移除回执在同一事务保存离群边界、名册和账户状态。受限 PostgreSQL 与 Noise 装配全量 **57/57**。新增用例覆盖被移除账户状态、权限、同位置重入、换设备恢复原结果、主动离群、晚期状态写入失败回滚和迁移降级保护。
- `mp-im` 原生库回归 **923 通过 / 0 失败 / 5 原有忽略项**，旧 `mp-server --features im --lib` 编译检查通过。[实库回执](evidence/local-group-member-removal.json)记录迁移与测试范围。
- 独立 Wire2 移除协议和网关已接线。实库与 Noise 装配 **58/58**，独立网关策略 **4/4**，原生 IM 库复验 **923 通过 / 5 原有忽略项**。移除协议接线后的 SDK 基线为 **1131 通过 / 7 原有忽略项**，SQLite/传输 **17/17**。见 [网关回执](evidence/local-group-member-removal-gateway.json)。SDK 耐久移除另见上方最新增量，角色、浏览器接线和群消息继续实施。

## 原生 SDK 持久邀请

- 原生邀请与建群共用 SQLite 账户队列，经事务增加操作类型保持旧建群记录，按原操作 UUID 和原字节处理未知确认。回执验证目标群、可选字段的显式存在和精确成员版本。真实 SQLite 与传输边界 **17/17**。
- AppImSession 增加原票据作用域的队列和状态入口。空间恢复后完成接线后的 SDK 库回归 **1130 通过 / 0 失败 / 7 原有忽略项**，SQLite 与传输边界 **17/17**。补充网关准入用例也已通过，包含在最新实库套件中。
- 结果见 `evidence/local-sdk-invite-queue.json` 与本地副本 `output/standalone-web-im/sdk-invite-queue-acceptance.json`。完整 Auth/WSS 原生联验与浏览器邀请仍待执行。主任务仍 **2/19**。

## 前一检查点：群邀请稳定回执与独立网关

- 0141 与 `invite_group_member_once` 按租户、应用、调用者和原 UUID 保留首次结果。真实受限 PostgreSQL 用例通过，换连接重放旧邀请时，测试中后来移除的成员保持离群且账户状态不再写入。
- 独立网关注册 `messages.addChatUser` 为认证写方法。稳定请求复用建群的事务、取消和提交后发布逻辑，成功首次向三位当前成员发布，重放不多发。原生协议描述符 **1/1**，网关准入目录 **3/3**，旧 SDK API **86/86**。最初的 Noise 与 PostgreSQL 装配 **49/49**。空间恢复后的新增准入用例验证了同步、请求校验及配额边界。详见 `evidence/local-group-invite-gateway.json`。
- 稳定回执检查点见 `evidence/local-group-invite-receipts.json`。后续为原生和浏览器的持久邀请入口、完整 Auth/WSS 场景、成员移除和角色管理、群消息。新 WASM 构建暂停，当前仍 **2/19**。

## Web 私聊引用跳转

- 引用目标在当前已加载时间线内时，按完整作者 ID 和随机 ID 匹配，点击或键盘激活后滚动至原消息并聚焦。页外引用保留预览，草稿和当前会话保持。Web 全量 **132/132**，静态构建及 390px Chromium 键盘与真实滚动验收通过。Chromium 使用 SDK 端口夹具。真实发送者回复、页外定位和回复发送继续实施。回执 `evidence/local-reply-jump.json`。
- 同一 WASM 包摘要保持。OpenSpec 2.2/3.3 仍有未验收部分。

## 前一检查点：基本群邀请存储

- 新增共享 `invite_group_member`，群行锁内校验当前调用者、权限和同宿主目标，保留封禁边界。原子写入成员、成员区间、成员版本及所有现有成员的账户状态。群资料查询与邀请快照复用当前字段投影。
- 受限 PostgreSQL 合同 **47/47**，涵盖邀请后三人恢复快照、同目标并发、成员和管理员权限、封禁及最后一个收件人状态写失败后的整体回滚。服务库 **923 通过 / 0 失败 / 5 原有忽略项**。本轮严格服务库 Clippy 仍有 9 项原有诊断，涉及文件与 HEAD 一致。临时数据库和角色核验均为 0。
- 当前进展见 `evidence/local-group-member-invite.json`，本地副本 `output/standalone-web-im/group-member-invite-acceptance.json`。稳定操作回执、成员移除及角色写入、RPC 和通知传播、群消息和浏览器入口仍待推进。新 WASM 构建暂停。主任务为 **2/19**。

## 前一检查点：SDK 当前群视图与接收端引用

- 新增 SDK `im::group_view` 和 `AppImSession::current_group_view`，使用当前授权查询而非建群回执，保留精确双版本、当前角色、邀请者和兼容 wire 时间。原始 lease 在查询前检查、等待中取消、返回后再核验；票据关闭为 1302，解绑为 9010。下层模块不反向依赖 session。
- 最终固定 feature 组合库 **1130 通过 / 0 失败 / 7 原有忽略项**，当前群纯边界 10 项、原始 lease 3 项；群操作 SQLite 回归 **14/14**、最小 im,rustls-tls 编译及原生探针构建通过。严格库 Clippy 仍失败于 **115 项原有诊断**；37 文件与 HEAD 相同，sdk_api 的诊断行存在于 HEAD，新群视图和 session 无诊断。覆盖率未实测。
- 真实三账号 Auth/Noise/WSS 联验 **2/2**：建群确认丢失后同键恢复到原群；当前资料与角色读取保留版本 9007199254740993 / 9007199254740995，移除后成员版本为 9007199254740996，移除者得到 404，其余两人得到新名册。变化由测试 SQL 设置，不能当作角色写 RPC、通知传播或浏览器群聊。数据库和临时 Auth/网关角色核验均为 0。综合回执 `evidence/local-sdk-current-group.json`，本地副本 `output/standalone-web-im/sdk-current-group-acceptance.json`。
- Web 已保留同会话回复目标与片段，按纯文本引用气泡展示，无片段明确提示。历史在账号关闭后丢弃旧结果。Web 全量 **131/0/0**、类型检查、静态构建及 Chromium 登录壳布局回归通过；真实回复发送、入站回复和原消息跳转未验收。回执 `evidence/local-received-reply.json`，本地副本 `output/standalone-web-im/received-reply-acceptance.json`。
- 三处已授权 Harmony target 本次复核均不存在。经用户另行明确授权和重新核查，仅清理共享 target/debug/incremental，可用字节 19493699584→26977161216；清理回执 `output/standalone-web-im/cache-cleanup-20261203.json`。原生检查始终使用 20 GiB 保护，WASM 缓存保留、生成包摘要不变，新 WASM 构建继续暂停。
- 主任务仍 **2/19**。完整 AppImSession/Auth 生命周期、成员写入和更新传播、群消息、浏览器群及附件链路继续推进。代码未提交、未推送、未部署；后文的旧数量和磁盘余量均为历史检查点。

## 前一检查点：真实原生 SDK / Auth / WSS 建群恢复

- 三账号经实际 HostSignature、Ed25519 注册/挑战/Native Login、原生 ImCredentialProvider、Noise 和受信 WSS 连接独立网关。探针在收到真实建群响应后、写入本地结果前注入一次确认丢失，旧记录保持 Queued；关闭 bearer、重开 SQLite 并重新交换凭据后，服务器按原 UUID 返回同一群，replayed 从 false 到 true。
- 实际 PostgreSQL 只增加 **1 个群、1 条操作回执、3 名成员**；三账号均以公开 AccountSession 当前查询读取到同一群和完整 revision=0/member_revision=1，并与数据库值核对。探针和 Node 集成 **1/1**；这不是在加密帧上丢包，也不代表完整 AppImSession 或浏览器群 UI 已验收。
- 本地结果 `output/standalone-web-im/native-group-gateway-receipt.json`；综合回执 `evidence/local-group-sdk-gateway.json` 和 `output/standalone-web-im/group-sdk-gateway-acceptance.json`。原生探针按二进制摘要固定副本，不覆盖先前 pin。用例复用已编译的 Auth/网关/迁移及既有 WASM，不触发任何 WASM 构建。
- 新增探针的 Clippy 检查被旧 `im/group/common.rs:850` 的 never_loop 阻断，库同时有 114 个 warning；探针本身未进入 lint 阶段，不宣称通过。核心 SDK 源与下述已验 1117/14 检查点保持一致。结束时测试数据库、Auth/网关角色均为 **0**，磁盘约 **67 GiB**，WASM 摘要不变。
- 下一步为 SDK 当前群视图投影、AppImSession 完整生命周期实测、成员角色和群消息；新 WASM 构建仍暂停。主任务保持 **2/19**，当前改动未提交、推送或部署。

## 前一检查点：SDK 原生稳定群操作

- 新增独立 SQLite 群操作记录，稳定 UUID 和规范化请求先落盘，保留最终群引用/拒绝码。未知确认、重开及结果写入故障重放原始字节；同键不同内容冲突，不自动换 UUID。保存请求损坏或操作 ID 不匹配时拒绝发送并保留记录。
- AppImSession 原生新增 `queue_group_creation`、`group_creation_status`，数据库按 AppNamespace、可信 issuer、应用/账号/设备隔离，跨票据保留。群与私聊在同一队列所有者内并行；文件 gate、存储执行器和网络前后复查原 lease/身份，关闭或过期取消两个驱动。
- 最终当前 feature 组合库测试 **1117 通过 / 0 失败 / 7 原有忽略项**；真实 SQLite 与 transport 边界合同 **14/14**；最小 `im,rustls-tls` 编译通过。原生 API 示例由 Rustdoc 编译。不能将上述替身边界合同当作真实 Auth/网关恢复或浏览器群聊。
- 严格 SDK Clippy **未通过**：115 项诊断，37 个相关文件与 HEAD 字节相同，另一个 sdk_api 文件的诊断行均已存在于 HEAD；新增 group_operations 和 session 接线无诊断。未实测覆盖率，不宣称达到覆盖率门禁。较早的 119 项是另一检查点，不称为本轮修复了 4 项。
- 验收回执 `evidence/local-group-ops.json`，本地副本 `output/standalone-web-im/group-operations-acceptance.json`；接口与示例 `web/apps/im/docs/group-operations-sdk-api.md`。后文环境和旧测试数量均是历史检查点，以本节与新回执为准。
- 本轮环境核验 Docker **29.7.2** 正常响应，磁盘约 **68 GiB**，未扩大清理范围。新的 WASM 构建仍暂停；SDK 与真实网关联验、群投影、角色、群消息及浏览器导出继续推进，任务仍 **2/19**，工作区未提交/推送/部署。

## 当前已接通

1. React 19.3.1、Astryx 0.7.16、Vite 8.4.1、TypeScript 5.9.3 与独立静态构建；tweb 快照、许可证及参考文件哈希已登记。
2. 同源身份宿主、持久化不可导出的 Ed25519 设备密钥与独立 Noise 身份、原生密码登录、设备签名证明、真实 Wire2 和实例级身份读取；退出关闭 socket，刷新不保留页面登录态。
3. 16 位小写字母数字用户名在终端用户入库时自动分配并唯一，既有用户补齐；新建会话直接搜索用户名或昵称，不要求交换联系码。资料和查找限制在当前租户及应用。
4. 已验证 native 宿主成员关系持久化，最后设备退出后用户仍可查找。设备凭据仍撤销，成员关系不作为登录凭据。离线留言复登后恢复，用户名保持且消息不重复。
5. 真实双账号双向中文/emoji 私聊、实际已读回执、精确 64 位 ID、SDK 持久化队列接线和真实发送结果。
6. tweb 参考布局：360px 侧栏、居中聊天区、浮动圆角顶栏和输入区；390px 单列返回、按会话保留草稿、输入法与换行、发送后焦点、会话本地搜索和键盘跳转。
7. 私聊历史按服务端 BigInt 位置升序，支持加载更早消息、重叠去重、并发合并及失败重试。真实 55 条历史跨过 50 条首屏后保留阅读锚点，新消息到达后旧页仍保留；分页按钮移除时键盘焦点留在聊天记录区。
8. 真实 WebSocket 入站丢帧后刷新复登，原持久发送条目恢复确认，双方历史均只有一条；出站丢帧的 Alice 队列在退出/登录 Carol 后保持未发送，切回 Alice 才恢复。
9. 交互私聊入口 `pnpm --filter @mp/im-web start:acceptance` 共用正式迁移、受限角色和两个独立窗口。早期因磁盘预检拦截，空间恢复后实际启动与回收已通过，见顶部增量。
10. 同一持久设备单活动标签：Auth 前取得设备租约，占用时零新增注册请求和 IM socket。原页正常退出、直接关闭或登录失败后，另一标签均可登录。单页并发认证、关闭后延迟认证及释放途中重开有回归；没有跨标签传递凭据或偷锁。
11. 已接入 Native Device Session 授权观察。Auth 401 或原用户绑定丢失/变化后，移除聊天端口、关闭 SDK、销毁草稿和页面会话，再释放标签租约；不自动申请新 IM 凭据。真实会话读取 200、撤销后清屏及另一账号仍在线、显式复登恢复历史、旧令牌仍为 401 已验证。临时服务/网络错误不直接注销。

## 验证证据

当前已完成检查：前端 13 文件/84 单测；浏览器设备/SDK/键盘 7；真实 Auth/Wire2/私聊/生命周期/分页/队列恢复 **10/10**；宿主/预检/启动/依赖/密钥 **20/20**；用户名及成员关系 SQL 5；网关库 919 通过与 5 个原有忽略项。`mp-server` native lib 类型检查、两份手写 WASM 声明严格编译、复用现有 WASM 的前端生产打包通过。生成 WASM 的 SHA-256 与暂停前一致。

后续多标签版本：前端 **15 文件/94 单测**、TypeScript 与生产构建通过；本轮真实浏览器 **6/6**，包括新增多标签 3 项及原有发件箱/生命周期 3 项复测。先前 10 项为独立旧检查点，不将其称为本轮全量重跑；新回执为 `evidence/local-browser-tabs.json`。OpenSpec 严格校验通过。

授权观察版本：前端 **16 文件/116 单测**、TypeScript 与生产构建通过；宿主/启动/依赖/预检/密钥 **21/21**。授权、队列、退出与标签联合回归 **7/7**；该联合回归在最后一处 JSON-null 401 错误体健壮性修复前执行，修复后以单测和撤销全链路单独复验，不将其称为完整 14 项浏览器全套通过。前端默认最多 2 个 worker，低空间时使用单 worker。

授权观察回执：`evidence/local-browser-authorization.json`；原始日志及当前源文件摘要在其中。失效截图 `output/standalone-web-im/authorization-expired.png` 已检查。该版本复验后临时数据库/角色均为 0，WASM 摘要与暂停前一致；最新可用空间约 6 GiB，仍低于完整启动门槛。

SQL 包括 2 万既有用户的原子回填，先复现共享锁耗尽，再修复为先建唯一索引并使用迁移已持有的表锁，约 1.3 秒通过。190 个 HEAD 既有迁移哈希不变，4 个新增草稿迁移覆盖 Core 0057/0058、IM 0138/0139。

- 综合回执：[`evidence/local-browser-dm.json`](evidence/local-browser-dm.json)。
- 截图：`output/standalone-web-im/dm-alice.png`、`dm-bob.png`、`dm-mobile.png`、`history-pagination.png`。
- 接口与示例：[`web/apps/im/docs/user-discovery-api.md`](../../../web/apps/im/docs/user-discovery-api.md)。
- 私聊服务接口、历史及队列示例：`web/apps/im/docs/private-chat-api.md`；启动说明：`web/apps/im/README.md`。真实浏览器完整输出：`evidence/local-browser-final.txt`，当前启动拒绝回执：`evidence/local-acceptance-preflight.json`。
- 初始身份回执、受限原生登录合同和依赖镜像回执继续保存在 evidence/，不得用早期次数替代最新结果。
- 完整依赖 Clippy 仍有先前记录的 119 项 SDK 基线错误，未声明全仓库门禁通过。

## 环境与空间

专用 Docker PG/Redis/MinIO 只绑定 loopback；Auth/Dist、独立 WSS 网关、身份宿主和 Vite 当前以原生进程夹具联验。每次使用新隔离数据库，正式 `mp-migrate up --set core,im`，保留迁移和非 owner 权限门禁，结束关闭自有进程并清理数据库及凭据。

用户已分别授权清理指定的其他 worktree target、zymi-services-rs 的 WASM/debug 缓存、Matrix Rust target，以及两处 F6 临时 target；均按精确路径和活跃句柄复核执行。最后两处清理的实际余量约 15 GiB，后续受系统占用波动约 13–17 GiB，不能用 du 合计大小推断必然释放量。指定 WASM 缓存的新保留要求已记录，后续不再清理或重编。

本轮结束时约剩 **8.6 GiB**，Docker 29.7.2 限时查询正常；临时浏览器数据库和服务角色均为 0。当前交互入口继续返回空间不足，未启动可见窗口服务，也未扩大其他缓存清理范围。OpenSpec 严格校验通过。

多标签版本结束时，空间约 **5 GiB**，继续暂停 WASM 构建及完整 Docker 启动；仅复用固定原生二进制和既有 WASM 进行有界浏览器联验。测试数据库/服务角色清理后为 0，Docker 正常响应。最新精确余量见多标签回执。

本任务过期 native 产物和自己的 WASM 编译缓存也已清理，生成的 pkg-web、静态包和固定原生运行副本保留。完整 Docker 构建/启动的 20 GiB preflight 保持；当前仍可能不达门槛。小步原生检查带磁盘下限停止保护，曾触发停止而非继续写满。

## 剩余工作

最新群操作检查点：`groups::create_group_once` 与 IM 0140 已通过 **25/25 原生实库合同**，涵盖稳定 UUID 重放、不同内容冲突、当前 scope/宿主/群资格、同键并发、跨创建者/应用/租户、故障与外层回滚、复合外键和本迁移 down.sql。规范化复用及脱敏 Debug 重构后，25 项和 **919 个库测试 / 0 失败 / 5 原有忽略项**均重新通过。严格 Clippy 仍有 **9 项旧错误**，7 个文件重新比对与 HEAD 一致，新 groups 模块无诊断。

迁移锁 **200 文件**，190 个 HEAD 迁移摘要不变；Rustfmt、差异空白和 OpenSpec 严格校验通过。回执 `evidence/local-group-requests.json`，本地可打开副本 `output/standalone-web-im/group-requests-acceptance.json`。本轮结束临时数据库/角色均为 0，Docker 29.7.2 正常，记录时余量约 **5.7 GiB**。旧 9/15 项回执保留为历史检查点，不能代表当前新增操作功能。

上述 25 项是存储层历史检查点；后续协议与控制器进展见下节。兼容 501 保持，3.1/3.2 未勾选，总体仍 2/19；新的 WASM 构建保持暂停，完整 Docker 启动仍需 20 GiB。当前改动未提交、推送或部署。

键盘可视区增量已完成：前端 **17 文件/120 测试**、TypeScript 与生产构建通过；真实 Auth/Wire2 页面上的模拟键盘 **1 项**，原有双向中文/已读和 55 条分页 **2 项**复验通过。不是完整浏览器全套或真机/WebKit 验收。接口 `web/apps/im/docs/chat-viewport.md`，证据 `evidence/local-chat-viewport.json`，本地副本 `output/standalone-web-im/chat-viewport-acceptance.json`；截图已检查。群操作去重另在原生层持续实施，迁移锁新增 IM 0140 后为 200 文件，兼容建群保护及 WASM 暂停保持。

最新群状态增量：新增 `mp_im::groups::create_group_with_state`，把群资料与全体初始成员的账户 SEQ 快照放在同一事务。通过实际状态读取器补拉完整群与角色；大 SEQ、并发、外层中止、跨作用域连接复用及状态/最终提交故障均有原生合同。当前精确测试数及源码摘要见 `evidence/local-group-state.json`；接口和例子见 `web/apps/im/docs/group-storage-api.md`。没有注册 RPC、发布在线更新或接通 SDK/浏览器群视图，不将局部恢复存储当成完整群聊。以下原 9 项与库回归数字属于前一资料存储检查点，保留以便区分历史回执。

群状态检查点为实库 **15/15**、IM 库 **919 通过 / 0 失败 / 5 个原有忽略项**；迁移锁 198、Rustfmt、差异空白及 OpenSpec 严格校验通过。严格 Clippy 仍有 9 项旧错误，7 个文件重新验证与 HEAD 完全相同，新 groups 模块无诊断。最终数据库清理后为 0，Docker 29.7.2 正常，余量约 **4.9 GiB**。可交付本地回执 `output/standalone-web-im/group-state-acceptance.json`；新的 WASM 构建继续暂停，完整 Docker 20 GiB 门槛不变。

共享群存储已实现 `mp_im::groups::create_group`，复用既有资料、成员及历史区间表。原生受限 PostgreSQL **9 项合同通过**，覆盖初始成员去重/唯一创建者、可见性、标题及人数上界、租户/应用隔离、三条写入分别失败与 COMMIT 失败的整体回滚。同连接跨作用域复用和事务 GUC 清理亦通过；独立错误类型保持单向依赖。RPC、群 Updates、v2 chat 发送/历史和 UI 尚未开放，3.1/3.2 保持未完成。

本轮 IM 库 **919 通过、0 失败、5 个原有忽略项**。严格 Clippy 报 9 项错误，涉及 7 个文件，均与 HEAD 内容完全相同；未指向新群模块，未声明门禁通过。完整 SDK 先前的 119 项错误是另一检查范围，不能与此合并计数。迁移锁仍为 198 文件，OpenSpec 严格校验通过。未获新清理授权前不删除额外缓存；新的 WASM 构建仍暂停。

原子群存储回执：`evidence/local-group-storage.json`；原始 RED、9 项最终合同、库回归和 Clippy 输出保存在回执列出的日志。接口及例子：`web/apps/im/docs/group-storage-api.md`。本地交付回执副本：`output/standalone-web-im/group-storage-acceptance.json`。测试数据库清理后为 0，Docker 29.7.2 正常；记录时余量约 8.6 GiB。整体任务仍 2/19，当前改动未提交、未推送、未部署。

- 1.2 附件交互真实收发和许可/分发审查；1.4 全新完整 Docker 栈与可重复启动清理。
- 2.1 用户注册和 OTP 宿主装配继续实施。首次 Auth 复核竞争、Native Device Session 撤销及同设备账号缓存隔离已通过真实浏览器复验。
- 2.2 回复发送继续实施。私聊发件箱、重试、同设备断线补收及本地验收命令已完成 2.3/2.4 核对。
- 群及会话管理、附件生产授权闭环、其余浏览器能力、WebKit、完整运行与交付审查。

推进顺序和不重复踩坑的说明见 [`development-notes.md`](development-notes.md)、[`design.md`](design.md)、[`tasks.md`](tasks.md) 与根 BugFixIndex.md。

## 建群协议与控制器检查点（2026-12-03）

既有建群请求增加稳定 UUID，响应增加规范群引用和 replayed，均保留旧字段编号。协议相关 **23 项**和旧 SDK API **86 项**原生兼容测试通过。新的 `group_create::create_chat_handler` 已完成 v2/当前身份/双同步基线/输入门禁、事务内取消、提交后发布与安全重放；受限 PostgreSQL 和真实 Noise-bound dispatcher 合同增至 **31 项通过、0 失败、0 忽略**。

确认丢失测试区分提交前超时与最终 COMMIT 中超时：前者整体回滚且零发布，后者成功提交后仍通知成员，重试返回原引用。在线通知发布失败保留成功及可恢复状态。可信宿主夹具直接绑定身份，不能将其称为完整 Auth/JWT 或生产 WSS 验收。

回执 `evidence/local-group-rpc-controller.json`，可打开本地副本 `output/standalone-web-im/group-rpc-controller-acceptance.json`，API 与示例已更新。此回执只覆盖协议和控制器；独立网关生产注册、Redis 状态传输、SDK 稳定操作持久化/当前群视图、群角色及消息仍继续推进。旧 SDK 结构体仅补可选字段，不代表已具备稳定群创建 API；浏览器入口尚未开放。

Redis 合法状态接收的 RED 已修复，之后畸形 StateEntry 的 RED 也已修复并全量复验，IM 库 **921 项通过 / 0 失败 / 5 原有忽略项**。发送格式的下一轮已触发运行时 stub RED，补实现后的编译多次因磁盘跌破 4 GiB 中止，**尚未取得 GREEN**；921 项是前一接收路径检查点，不能声称当前发送源已全量通过。当前也没有新的严格 Clippy 通过回执。

最后只读检查：迁移锁 200 文件有效，190 个 HEAD 迁移摘要未改；WASM 摘要仍为 `a2a64676c3e6453dbf9083330b49b646582e24147e3a3b3daae020334fe7939a`，Docker 29.7.2 正常响应，自有群合同数据库为 0。Rustfmt、差异空白和 OpenSpec 严格校验通过。磁盘约 3.8 GiB 时暂停新的原生构建，等待足够余量再继续；没有活跃的自有构建可等待。此前未答复的其他临时 target 清理申请仍不视为授权，未新增缓存删除或恢复 WASM 构建。

连续复查后目标进入磁盘阻塞状态：余量约 3.7 GiB，必要原生验证无法在既定保护下运行，无活跃构建可等待。此前已授权清理的五处非保留缓存目录均已不存在；两处 Android/Dart 临时 target 的申请仍未获答复。需外部空间恢复，或收到该申请答复并重新检查活动使用后继续。新的 WASM 构建保持用户要求的暂停；整体任务未完成、未缩减，发送路径未取得 GREEN、网关与浏览器接线仍待推进。

## 恢复后增量：建群网关、中继与当前视图（2026-12-03）

用户恢复目标后，磁盘实查约 12 GiB，按原保护继续；没有执行额外缓存删除。前节阻塞为历史状态，目标现保持 active。

- 独立网关已注册稳定建群处理器，共用 quota/publish；RPC 策略补入认证写操作。装配测试先返回 InvalidConstructorId，策略测试先失败于条目 0/1，修复后通过。
- Redis 状态接收、结构约束及发送格式完成 GREEN。真实 Redis 双网关合同证明创建者在本机、受邀者在另一节点收到并解开 Noise 状态；状态仍只推进自己的 SEQ，不占消息 PTS/QTS。身份由可信测试宿主绑定，此用例不表示完整 Auth/JWT、TCP/TLS 或浏览器建群。
- 新增共享 `read_group` 当前视图：同一 SQL 快照校验活跃宿主及当前成员资格，返回最新资料、成员角色/权利及 64 位资料和成员版本。先观察到显式 stub RED；当前资料、原始回执不变、移除/停用/删除拒绝、非法/跨范围 scope 与租户 GUC 清理通过。当前读取尚未注册公开 RPC 或接入 SDK。
- 最新实库合同 **38/38**，IM 库 **922 通过 / 0 失败 / 5 原有忽略项**，网关 binary 目录单测 **1/1**。严格 Clippy 仍为 **9 项基线错误**，涉及 7 个文件重新与 HEAD 比对一致；新模块无诊断，不能声明该门禁通过。
- 本轮网关固定副本 `runtime/bin/mp-im-gateway-group-state` 配合含 200 文件的迁移工具和既有 Auth/WASM，真实浏览器私聊回归 **4/4**：中文/已读、离线联系人搜索、55 条历史与模拟键盘。完整进程启动、策略注册和私聊链路无回归；不是完整浏览器全套、真机/WebKit 或建群验收。
- 回执 `evidence/local-group-gateway.json`，本地副本 `output/standalone-web-im/group-gateway-acceptance.json`。迁移锁、190 既有迁移、原 WASM 摘要、格式与 OpenSpec 再验；新 WASM 构建仍暂停，完整启动仍需 20 GiB。当前改动未提交、推送或部署。

下一步接通当前资料查询 RPC、SDK 稳定操作与结果持久化，再推进角色和 v2 群消息，继续完整原始附件及兼容验收范围。任务 3.1/3.2 保持未勾选，总体仍 **2/19**。

## 当前阻塞：群资料版本协议测试（2026-12-03）

下一步已完成版本合同设计和 `group_view_contract_test.rs` 测试准备；尚未改协议字段或实现查询 RPC。必要原生编译期间触发 4 GiB 停止保护，随后连续三轮确认余量约 3.2 GiB，且没有活跃构建可等待。目标因此重新标记 blocked，等待外部空间恢复或此前缓存清理申请的答复。测试尚未运行，不属于有效 RED；最新已验证检查点仍是前节 38 项实库、922 项库测试和 4 项浏览器回归。

完整目标未缩减、未完成，所有源码和证据保留。新的 WASM 构建继续暂停，未推断新增清理授权。恢复后先运行该协议测试，再继续当前群查询和后续 SDK/群消息；状态回执 `evidence/local-group-view-pending.json`。

## 授权清理后恢复：当前群查询 RPC（2026-12-03）

用户已明确批准并完成此前两处 Android/Dart 与另行确认的三处 Harmony 临时 target 清理。每处删除前复核规范路径、非符号链接、lsof 和进程引用，源码保留；审计回执 `evidence/authorized-android-dart-cache-cleanup.json`、`evidence/authorized-harmony-cache-cleanup.json`。只删除获准目录；新 WASM 构建继续暂停。

先后恢复协议、RPC stub、网关装配与策略目录的真实 RED→GREEN：当前 `messages.getFullChat` 已作为认证只读方法装配，受 v2 身份及内存/持久同步基线保护。响应保留旧 result，新增 optional int64 资料/名册版本，真实时间和邀请者来自数据库；旧 int32 字段仅作兼容投影，读取不运行写配额、不发布或分配消息位置。

当前实库合同 **42/42**，覆盖新查询内容、无副作用、拒绝边界及旧连接保护；库测试 **923 通过 / 0 失败 / 5 原有忽略项**；网关目录单测 **2/2**；相关协议 **25/25**；旧 SDK API **86/86**、群查询封装 **1/1**。严格 Clippy 仍为 **9 项基线错误**，7 个涉及文件与 HEAD 一致，新模块无诊断，门禁未通过。测试中时间、邀请者及大整数版本有实际值断言；所有资源中止和编译修正不计 RED。

磁盘现已恢复到 20 GiB 门槛以上，Docker 启动预检通过，先前空间阻塞解除、目标 active。以本轮固定网关复验既有浏览器私聊 **4/4** 通过，不能将其称为浏览器群查询。自有群/浏览器数据库和 Auth 角色均为 0；迁移锁 200 文件、190 个 HEAD 摘要和原 WASM 摘要再次核验。新回执 `evidence/local-group-view.json` 和本地副本 `output/standalone-web-im/group-view-acceptance.json` 已保存、解析，记录结果及范围。

接下来推进 SDK 稳定建群操作及结果持久化、完整当前群投影，再实现成员/角色写入和 v2 群消息，继续原始附件及浏览器兼容验收。任务仍 **2/19**，未提交、推送或部署。


## 2026-12-20 WASM 恢复构建与真实验收回执

已按用户授权恢复 WASM 构建。Apple `ar` 生成的 ring 归档缺少成员，使用 Homebrew `llvm-ar` 后以 `legacy-client,indexeddb,js,client-storage-indexeddb,p2p` 成功生成 `pkg-web`，WASM SHA-256 为 `1ac8bf5ff251a5752b8463148846227bf0c1d05489eba201e298014e097ccecd`。独立导出检查通过，包含 AuthManager、群聊、附件、消息管理和通话入口。

本轮本地门禁通过独立 SDK 导出检查、21 项预检、TypeScript、Vite 静态构建、分发 4/4、Vitest 326 项和 Chromium 137 项兼容测试。Docker preflight 通过，镜像 `standalone-web-im:local` 已构建。真实 Docker 私聊回复、基线矩阵、设备登出双场景和 Web Push 通过。

群创建、消息操作、附件和通话的完整 Docker 场景仍分别在群创建对话、首条转发目标消息、私聊附件回执和两个设备通话公钥发布阶段超时，因此 3.1、3.2、3.3、4.1、4.3、4.4、5.1、5.2、5.3、5.4 继续保持未完成。完整回执见 [WASM 构建与验收](evidence/local-web-wasm-build-20261220.json)。

构建前确认无 Cargo/Rust 进程和句柄后清理 `target/debug/incremental`，磁盘余量从约 13 GiB 恢复到约 47 GiB。WASM target、源码和生成包保留。

## 2026-12-20 真实 Docker 浏览器验收收口

修复并重建 WASM 后，文件 RPC 不再调用 `std::time::Instant`，通话终端和群/消息动态对象不再丢失 JSON 字段。前端补齐群 payload 解析、提交回执后的更新补拉和成员版本重读，独立验收夹具提高文件连接与网关 RPC 配额以覆盖完整附件场景。

最终 WASM SHA-256 为 `da98e6e22dcbe38d7ca9e36a497f4d4e53f512c6359666d9428cb3513e8ada25`。真实 Docker Chromium 验收已通过消息操作、三账号群生命周期、私聊及群聊四类附件和在线/离线邮箱通话，附件 8 个对象均核对摘要。4.1 的粘贴/拖入/取消全边界以及 5.3 的完整 Safari/WebKit 交付继续保留未完成状态。详见 `evidence/local-web-wasm-build-20261220.json` 和 `docs/bugfix/BugFix-20261220-web-im-docker-acceptance.md`。

WebKit 复验补充：最终 Docker WebKit 矩阵 **10/12** 通过。群聊、消息操作、私聊恢复、设备管理、Web Push 和基础场景通过。附件媒体预览和通话媒体采集是剩余两个 WebKit 失败点，分别表现为合成媒体范围读取 `AbortError` 与呼叫发起前媒体采集失败。对应证据已追加到 `evidence/local-web-wasm-build-20261220.json`，5.3 继续保持未完成。

附件入口补验已通过：最终 Chromium Docker 场景把图片从剪贴板粘贴、视频从拖入区域送入待上传队列，随后完成私聊及群聊的真实上传、分片续传、收发、下载和 SHA-256 校验。4.1 仍只剩真实取消与单消息幂等的独立边界。

4.1 又补充真实上传取消：挂起预签名 PUT 后通过界面取消，待发送条目和消息均未产生，后续八个正式附件对象仍全部通过。当前只剩单条消息幂等的独立真实边界。

附件验收再补重复提交：同一图片发送按钮连续触发两次，真实数据库和对象存储仍只保留一条消息及一个对象。4.1 的主要真实边界现已通过。

最终 WebKit Docker 矩阵 **12/12** 通过，通话与附件场景均纳入。视频预览在 WebKit 的自动播放策略下记录未自动开始，但用户触发的媒体读取、音频播放、图片预览、下载及摘要校验均通过。4.1 与 5.3 已满足当前验收范围。

## 2026-12-20 文档与分发收口

能力台账、任务清单和 Web IM README 已按生成 WASM `da98e6e22dcbe38d7ca9e36a497f4d4e53f512c6359666d9428cb3513e8ada25`、Docker 镜像 `sha256:2b04856ec137b4d1b3e8bad3deb25c1629e250ac7149a80b873ae4bf8b18f354` 及 Chromium/WebKit 场景结果更新。任务 1.2、3.1、3.2、3.3、4.1、4.3、4.4、5.1、5.2、5.3、5.4 已标记完成。Safari 真机推送与系统通知栏属于独立厂商范围，WebKit 视频自动播放被浏览器策略阻止时记录为 `playbackStarted=false`，范围读取、下载、音频和图片预览仍通过。

`pnpm --filter @mp/im-web build` 和 `pnpm --filter @mp/im-web test:distribution` 已再次通过，静态清单 SHA-256 为 `7c28b4787f77a010cfd2dd2b27b69c84eb11f9082f18c274ac80b31e9aec4dc9`。当前工作树改动已完成待提交审计。
