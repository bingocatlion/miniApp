# BF-20261127-48 · 普通私聊通知引用解析

RED 中完成同步的 Wire2 客户端把普通私聊通知的 `conv_…` 送入 `messages.getPeerDialogs`，旧服务返回 `400 peers must not be empty`，宿主无法从引用获得会话坐标。

现有 RPC 新增可选字段 10 `session_ref`。它使用同一受限 PostgreSQL 租户事务，根据现存的唯一推送引用读取当前宿主和账号可见的私聊。未知及范围外的引用都返回空列表，格式错误和混用选择条件会返回明确的参数错误。新分支沿用 Wire2 能力和同步基线检查。Rust SDK 的 `AccountSession::resolve_push_dialog` 返回宿主可用于导航的 `DialogId`。

真实 Wire2 和 PG17 验证从经原生加密端点发送的供应商载荷取得引用。收件人在新连接上同步后可打开匹配的会话及最新未读位置。另一个账号、宿主和租户均无法查到它。协议描述符测试锁定字段号和既有请求、响应标签。
