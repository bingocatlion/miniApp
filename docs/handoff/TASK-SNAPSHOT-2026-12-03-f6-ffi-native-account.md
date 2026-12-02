# F6 Swift 和 Kotlin 原生账号

`MpSdk` 的 UniFFI 宿主面新增三个异步入口，覆盖发码、注册以及口令或验证码登录。验证码有效期以秒返回，认证成功只返回平台用户引用。Rust 工作任务持有的口令和验证码由 `Zeroizing` 清理。现有通用绑定错误无法携带平台数字码，因此新增原生账号错误保留 1005、1104 等 UI 所需结果。 [宿主用法](../detailed-design/sdk/bindings.md#swift-和-kotlin-原生账号)

修改前的 UDL 在生成合同报 `Swift missing func requestNativeOtp`。修改后，原生 Foundation 四项合同通过。按 `host,im,animation` 重新生成 Android Kotlin 文件，旧 UDL 生成结果与提交前文件逐字节一致，更新后的 Android 工程通过离线 `:compileDebugKotlin`。

Swift 和 Kotlin/JVM 分别加载这次生成绑定的真实原生库，各完成 14 个本机回环请求。服务夹具验证宿主 HMAC、设备 Ed25519 签名和匿名与已绑定凭据的交替使用。两端验证限流、以 1104 切换验证码登录、带前导零的验证码、注册后凭原账号绑定应用，以及退出使已绑定句柄失效。macOS Cargo 动态库触发已知的 LINKEDIT 对齐问题，使用同次构建的静态库与原符号清单重链，514 个导出一致。 [本机夹具](../../sdk/bindings-ffi/tests/native-account/fixture.mjs) [链接问题记录](../bugfix/BugFix-20261202-native-sdk-management-paths.md)

F6 4.7 尚需原生宿主登录界面、Web 等其他语言绑定、移动端设备制品以及真实本地 Auth 联调。 [OpenSpec 条目](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
