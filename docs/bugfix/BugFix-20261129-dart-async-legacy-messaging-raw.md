# BF-20261129-77 · Dart 旧版 protobuf 和频道举报异步完成

## 复现

三个 protobuf 入口和两个频道举报操作在 Dart 调用线程等待网络。旧的 `initConnection` 连接回归请求缺少 `device_model`，原生校验在请求发出前返回错误。

## 修复

原生入口复制 protobuf 请求和消息 ID 数组后提交任务。Dart 等待实例回调，复制二进制结果并释放原生缓冲区。错误状态和详情从执行任务回传。连接回归携带正确的最小 protobuf 字段。

## 验证

同 isolate 回环 HTTP 收到五个真实 WebSocket 升级请求并返回 403。Dart 按操作收到类型化网络错误，畸形 protobuf 在发出请求前返回输入错误。Rust 179 项通过，Dart 消息专项 18 项通过、1 项跳过。 [回归用例](../../sdk/bindings-dart/test/legacy_native_messaging_protocol_test.dart)
