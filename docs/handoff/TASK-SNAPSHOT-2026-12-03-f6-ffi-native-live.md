# F6 Swift 与 Kotlin 真实本地 Auth 联调

macOS 上编译当前 Swift 与 Kotlin/JVM 测试探针，加载同一份按 `host,rustls-tls` 生成的 UniFFI 原生库。两端使用各自的 Ed25519 实现签署设备挑战。共用的本地测试夹具启动实际 `mp-server`，连接 Docker PostgreSQL 17 和 Redis，通过私有进程管道传递回环邮件网关收到的验证码。 [服务夹具](../../crates/mp-server/tests/support/native_account_live.rs) [Swift 探针](../../sdk/bindings-ffi/tests/native-account/Probe.swift) [Kotlin 探针](../../sdk/bindings-ffi/tests/native-account/Probe.kt)

两端分别完成发码、注册、真实应用票据绑定与退出。退出后旧句柄和票据失效。口令登录成功后，连续错误口令按阈值触发 1104，发码冷却返回 1005。测试推进已消费注册挑战的时间后，两端用真实投递的登录验证码完成认证并退出。每套隔离数据库回读核对一条原生账号、两条已消费验证码、六份已撤销设备会话及已解绑设备。

Swift 和 Kotlin/JVM 各复跑 14 个既有回环请求并通过。完整分发凭据合同包含本地真实 Rust、Web、Swift 和 Kotlin/JVM 验证，20 项通过，零跳过。服务运行只使用本地网络与 Docker。

使用同一 `host,rustls-tls` 构建生成 Swift 和 Kotlin 绑定并编译两个探针。Kotlin/JVM 的生成配置使用 `android_cleaner = false`。将 `MP_TEST_NATIVE_SWIFT_PROBE` 指向 Swift 可执行文件，`MP_TEST_NATIVE_KOTLIN_JAVA` 指向 JDK 的 `java`，`MP_TEST_NATIVE_KOTLIN_CLASSPATH` 包含编译的探针 JAR 和 Kotlin、协程、JNA 库，`MP_TEST_NATIVE_FFI_LIB_DIR` 指向原生库目录。路径使用绝对路径。

```sh
scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test should_complete_live_native_account_through_ \
  -- --ignored --test-threads=1
```

本阶段验证 macOS Swift 和 Kotlin/JVM。iOS 与 Android 设备制品、宿主登录界面和其他语言绑定继续由 F6 4.7 跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
