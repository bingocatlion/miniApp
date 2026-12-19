# Rust、Web/WASM 与 UniFFI 映射宿主凭据接入

F6 4.7 增加可信宿主的缓存端口和刷新通知。构建、无效票据和显式令牌路径无需读宿主缓存。已验证票据省略显式令牌时，宿主端口提供当前缓存值，SDK 仅持有由 `Zeroizing` 管理的副本。启动配置会比较端口实例身份。原生账户模式拒绝配置映射宿主端口。

第一项红灯为未接入端口。第二项签名 HTTP 红灯显示设备续期收到 3414，宿主收到零次通知。绑定单飞与已绑定设备续期现在都能在设备锁释放后发出刷新信号。接收方仍使用已有的 `update_host_user_token` 进行验证，同账号换新保留应用会话。

本机 Foundation、设备会话和桥接夹具在默认构建通过 47 项，在 `im,p2p` 构建通过 50 项，均无跳过。测试包含并发首次绑定被拒、过期设备重签时被拒、同账号设备回执替换和原票据继续有效。

## Web/WASM 验收

Web 宿主可选配 `ports.hostUserTokenProvider`。旧 WASM 上的新增浏览器用例在缓存为空时得到 1000。接线后，有效票据且缓存为空返回 9011，宿主缓存就绪后可绑定。Auth 续期返回 3414 时宿主只收到一次 `requestRefresh('rejected')`，异步回调拒绝由 WASM 处理。宿主提交同账号新令牌后，浏览器使用原应用票据、更新后的设备会话完成 OAuth 授权。

本机 Chromium 验证常规宿主三项、包含 IM 夹具的完整浏览器组六项。Web 宿主类型检查与 13 项单元测试通过。通过本地 Docker PostgreSQL 17 和 Redis 运行真实 Auth 合同，验证 Dimina worker 的授权拒绝、无效 scope、同意、兑换及后台授权记录。 [Web 端口](../detailed-design/sdk/bindings.md#web-映射账号) [浏览器用例](../../sdk/platforms/web/browser/launch-contract.mjs)

## Swift 与 Kotlin 验收

旧 UDL 的生成测试缺少 `forMappedAccount`。新增测试覆盖 Swift 和 Kotlin 的原生构造器、两个回调及刷新原因类型。无 IM 的原生宿主合同四项全部通过。Android Kotlin 源码使用仓库过滤器按 `host,im,animation` 重新生成，旧 UDL 的生成结果与提交前文件一致。

Swift 和 Kotlin/JVM 用本次构建的 UDL 与库运行签名回环合同。两端都验证启动无需读取宿主缓存，空缓存绑定失败，设备登记及挑战签名有效。Auth 返回 3414 后宿主收到一次刷新通知，提交同账号新令牌后原应用会话可发起 OAuth 授权。macOS Cargo 动态库出现已知 LINKEDIT 对齐问题，使用同次构建的静态库与原导出清单重链后，508 个导出一致。 [原生用法](../detailed-design/sdk/bindings.md#swift-和-kotlin-映射账号) [本机链接记录](../bugfix/BugFix-20261202-native-sdk-management-paths.md)

Android AAR、iOS XCFramework 的设备验收，以及原生账号交互登录、持久凭据、Harmony 与 Dart 端口适配继续由 F6 4.7 跟踪。 [SDK 契约](../detailed-design/sdk/mp-sdk-core.md) [Rust 复验](../../sdk/core/tests/platform_device_session.rs)
