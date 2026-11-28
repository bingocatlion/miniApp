# 原生宿主 IM 发件箱

真实 WSS 用例首先在宿主 `ImClient.configure_outbox` 的未实现入口失败。应用会话已有 SQLite 发件箱，原生宿主句柄缺少连接存储与异步绑定。

宿主首次配置目录时，SDK 从 Wire2 认证结果取得应用、账号和设备，再打开对应队列。断开 socket 后句柄继续持有本地队列，只有收到与原 `random_id` 一致的回执并写盘后才变为 `Sent`。Dart 异步回调在 native 任务结束前持有 ImClient 引用。宿主退出后现有句柄释放队列访问。

真实平台 Auth 与 WSS 验收及实际 Dart FFI 均覆盖断线入队三条、重建句柄自动回放、PG17 每条只写入一次和重复提交。Swift 与 Kotlin 绑定从启用 IM 和动画的默认 UDL 重生成。

本地 macOS 27.2 的 Dart 加载器拒绝默认链接器产物的 LINKEDIT 对齐。验收从同一次构建的静态库用 Rust LLD 和本机 macOS 26.5 SDK 重链接，并对测试动态库做临时签名。该产物通过实际 Dart FFI 加载与 Wire2 用例。
