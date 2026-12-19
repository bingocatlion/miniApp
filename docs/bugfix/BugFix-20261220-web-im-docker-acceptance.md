# Web IM Docker 验收链路修复

## 问题

新版 WASM 接入后，真实 Docker 浏览器场景在群聊、消息操作、附件和通话阶段分别出现空 JSON、WASM 浏览器时间 panic、历史缓存未刷新、群事件无法识别和通话终端窗口不关闭。附件全量回归还会被文件连接与 RPC 限流夹具提前拒绝。

## 修复

- 统一 WASM 动态 JSON 返回为 `JSON.parse` 路径，覆盖群结果、消息查询、邮箱、通话信号和终端事件。
- 在 WASM 文件 RPC 适配器使用 `web_time::Instant`，避免 `wasm32-unknown-unknown` 上的 `std::time::Instant` panic。
- 前端解析 `payloadJson` 群更新，补充消息短更新刷新、持久发件箱确认后的 `pollUpdates`，以及成员版本的有限重读。
- 为本地验收宿主提供可配置的连接额度，并把网关 RPC 限流设置作为本地夹具参数，避免合法附件和通话回归被基础设施配额截断。
- 将浏览器验收定位器改为匹配真实消息气泡的直接文本节点。

## 回归

- `browser-message-operations.integration.test.mjs` 通过，覆盖编辑、撤回、回应、转发、回复、搜索、置顶和未读。
- `browser-group-lifecycle.integration.test.mjs` 通过，覆盖三账号角色、移除、重入、历史和断线续收。
- `browser-attachment-writes.integration.test.mjs` 通过，私聊及群聊图片、视频、音频、普通文件、预签名分片重试、摘要和未授权链接均通过。
- `browser-call-wire2.integration.test.mjs` 通过，覆盖在线和邮箱恢复、设备隔离、TURN 音视频与挂断终端。
