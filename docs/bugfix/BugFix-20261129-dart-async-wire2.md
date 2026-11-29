# BF-20261129-62 · Dart Wire2 异步连接与退出

## 复现

Dart 分析器拒绝对 `ImClient.create` 的异步调用，旧构造器及登记和退出由 C ABI 在调用线程等待协议操作。

## 修复

Dart 使用 `ImClient.create` 并等待登记和退出。C 入口复制字符串后提交任务，回调返回句柄或错误，任务持有 IM 实例直到回调发送。平台构造与原始 Wire2 构造共享完成格式。旧同步入口由新的异步符号取代，应用应使用配套的 Dart 包和原生库。Rust Wire2 验收调用点同步迁移为可等待接口。

## 验证

Dart 分析器、C 头文件检查及 179 项 IM/P2P Rust 绑定测试通过。Dart 链接测试验证原始异步构造返回输入错误，以及平台 E2EE 在加载原生库和签名之前返回 9012。本机 PostgreSQL 17 的真实 WSS 流程验证平台签名、凭据续期、推送登记与解绑。真实 Wire2 WebSocket 流程验证原始凭据建连、离线出站重放、令牌轮换、共享设备解绑和退出。验收动态库由本次 Rust 静态库重新链接，用于绕过本机 Cargo 动态库的 Mach-O LINKEDIT 对齐问题。 [Dart 测试](../../sdk/bindings-dart/test/im_platform_encryption_test.dart)
