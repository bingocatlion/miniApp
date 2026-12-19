# 独立 Web IM 静态包部署与回退

从仓库根目录运行 `pnpm --filter @mp/im-web build`。发布整份 `web/apps/im/dist`，保留上一版目录和各自的 `SHA256SUMS`。在待发布目录内检查每个文件，任何校验失败都应在切换前修正。

```sh
cd web/apps/im/dist
shasum -a 256 -c SHA256SUMS
```

Linux 环境也可运行 `sha256sum -c SHA256SUMS`。同一份校验清单覆盖 HTML、JavaScript、CSS、WASM、许可文本与部署资料。回退时切换整份已校验目录，并保持公开 URL、Auth 租户、IM 网关和持久存储不变。

使用版本目录时，先在同一父目录创建指向完整新版目录的临时符号链接，再用原子重命名替换活动链接。回退时将同一链接切回旧版。独立验收静态服务为每次请求解析一次活动目录，正在读取的请求继续使用原目标。后续的页面、资产和 Worker 脚本请求使用切换后的目录。

完整 Docker 浏览器矩阵在调度前核对静态服务提供的部署说明、能力台账、tweb 来源与许可证。各文件在 `SHA256SUMS` 中各有一项，且摘要须与待验收目录中的字节一致。`CAPABILITIES.md`、`TWEB_SOURCES.md` 和 GPL 文本还须与受检工作树及源码归档中的原始文件一致。矩阵检查包括 Worker 在内的可运行网页资产，识别已知的 Telegram 端点和配置。若报告交付文件异常，从同一构建恢复整份静态包后复验。

完整矩阵先解析待验收的版本目录，再用该目录核验和运行 Chromium 与 Playwright WebKit。验收结束前，保留这份校验过的目录及其中的文件。

## 路由与身份宿主

- 在可信 HTTPS 来源提供静态文件。浏览器访问 `/`、`/login`、`/im`、`/im/` 和 `/im/c/conv_<64 位十六进制引用>` 时返回 `index.html`。`/im/` 直接返回页面，保留 Worker 的作用域路径。
- 原样提供 `/im-push-worker.js`，使用 JavaScript MIME 类型并允许缓存重新验证。推送注册在 `/im/`。音视频范围预览可使用同一个 Worker。从 `/im/` 加载的页面使用该作用域，首页等入口仅在根作用域可用时登记。页面内切换会话保持原文档作用域。媒体请求由当前预览所在窗口应答。静态包的 `SHA256SUMS` 包含该文件。
- 将 `/api/im-auth/` 及 `/oauth2/im:credentials` 转发到同源身份宿主。宿主从服务器环境读取 `IM_WEB_ORIGIN`、Auth 与 Dist 来源、`IM_WIRE_APP_REF` 和 Host Key 签名配置。
- 发布 `/assets/` 中的实际构建文件。未知资产请求及到达静态服务器的 `/im/media/<UUID>` 返回 404。让入口 HTML 和 `SHA256SUMS` 在切换后重新验证。带内容哈希的资产可以缓存。
- 浏览器配置使用同一 IM 应用与租户。设备证明、网关授权和对象存储策略继续由 Auth 与独立 Wire2 网关执行。

## 内容安全策略

在应用入口及 `/im-push-worker.js` 响应上设置 `Content-Security-Policy`。`connect-src` 保留同源 Auth 接口，逐项填写 Auth 签发的浏览器 WSS 网关源。开启附件直传时再加入与 `IM_ATTACHMENT_UPLOAD_ORIGIN` 一致的 HTTPS 对象存储源。源包括协议、主机和所需端口。Docker 验收入口直接使用本轮实际网关和对象存储的环回源。

下面的响应头适用于单个网关和一个附件直传源。部署时将示例域名替换为该环境的实际域名。

```http
Content-Security-Policy: default-src 'self'; connect-src 'self' wss://im-gateway.example.test https://uploads.example.test; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob:; media-src 'self' blob:; worker-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'
```

WASM 运行依赖 `wasm-unsafe-eval`。音视频范围预览使用同源地址。图片和兼容整文件预览使用 `blob:`。网页样式及 Worker 来源按上述策略配置。 [W3C Content Security Policy Level 3](https://www.w3.org/TR/CSP3/#directive-script-src)

## 浏览器操作耗时

浏览器开发者工具的调试日志 `im_operation` 记录操作名 `operation`、结果 `outcome`、毫秒耗时 `elapsedMs`、页面范围 `scopeId` 和操作编号 `requestId`。页面范围在重新加载时重新生成，和账号、设备及会话标识无关。

登录记录密码或验证码在 Auth 的绑定请求。重连记录浏览器发起的 Wire2 恢复尝试。历史和附件记录读取或传输请求。消息提交记录进入本地发件箱的时间，确认记录读取已发送或已拒绝终态的查询耗时。排队回执保持静默。结果为有限的分类值，调试记录不包含凭据、错误正文、聊天内容、附件名或服务地址。

## 验收与源码

部署后用不同账号检查登录、会话授权和消息送达。冻结 WASM 构建的可用能力以实际公开入口为准。受控浏览器测试和原生联验各自记录在工作区的验收回执中。

随包提供的 [能力台账](CAPABILITIES.md) 记录独立网关、网页入口、正式验收状态及频道与论坛的退役范围。源码归档也包含这份台账。

静态目录随包提供 [Web 前端源码](WEB-IM-SOURCES.tar.gz)。压缩包包含页面、样式、身份宿主适配器、工作区锁文件、构建脚本、上游归属及供前端重建的预编译 SDK。用 `SHA256SUMS` 核对压缩包及静态文件。准备工作区注明的 Node.js、pnpm 版本以及系统 `tar`，在解压后的目录执行下面两条命令。

```sh
pnpm --filter @mp/im-web install --frozen-lockfile --ignore-scripts
pnpm --filter @mp/im-web build
```

离线安装需要 pnpm 存储包含锁文件指定的依赖。已有完整的离线缓存时，可通过 `--store-dir` 指定它，默认缓存缺少依赖时不必改动锁文件。

```sh
pnpm --filter @mp/im-web install --offline --frozen-lockfile --ignore-scripts --store-dir /path/to/pnpm-store
pnpm --filter @mp/im-web build
```

在相同 Node.js、pnpm 和 `tar` 工具链下重建后，用原静态包的 `SHA256SUMS` 核对重建文件。源码归档统一文件时间和权限，收录的 `.mjs` 脚本由 Node 运行。

冻结 SDK 的生成命令、编译器版本和 Rust 依赖许可随静态包提供。`WEB-IM-SOURCES.tar.gz` 同时收录 `sdk/core`、`sdk/bindings-wasm`、本地协议与内核 crate、Cargo 锁文件和 Rust 工具链声明。许可清单记录基线依赖解析及二进制中可见的 crate 版本，Vite 在产物摘要与清单不一致时停止构建。`mp-im-protocol` 的权利确认继续由 `AB-P0-13` 跟踪。 [SDK Rust 源码说明](SDK-WASM-SOURCES.md) [Rust 依赖清单](SDK-WASM-RUST-LICENSES.json) [Rust 工具链版权文本](SDK-WASM-RUST-COPYRIGHT.html.gz) [SDK 许可证](SDK-WASM-LICENSE)
