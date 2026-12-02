# F6 Web SDK 真实本地 Auth 联调

实际 Chrome 和 WebKit 加载生成的 WASM SDK。测试使用本机 `mp-server`，由 Docker PostgreSQL 17 与 Redis 提供存储。浏览器回环服务只转发明确列出的 Auth 和分发方法，生产 issuer 校验仍由后端执行。验证码由真实通知 worker 投递到回环邮件接收端，通过测试进程间管道交给浏览器测试。 [浏览器合同](../../sdk/platforms/web/browser/native-account-contract.mjs) [服务夹具](../../crates/mp-server/tests/support/native_account_live.rs)

每个浏览器使用独立数据库完成 WebCrypto 设备证明、注册、真实分发票据绑定及退出。退出后旧应用句柄返回 9010，旧票据返回 1302。口令登录成功，连续错误口令达到阈值后真实 Auth 返回 1104。共享发码冷却返回 1005，测试移动已消费的注册挑战后，重新发码并用实际收到的验证码登录。最终 PostgreSQL 回读核对一条平台账号、两条已消费验证码、六条已撤销设备会话和已解绑设备。

Chrome 的分发凭据合同含真实 Web 和 Rust 账号用例，共 18 项通过。WebKit 27.2 单独复跑真实 Web 用例通过。Chrome 的 7 项 Web 回归合同也通过，含映射账号刷新、原生账号回环及 Dimina IM 桥。真实浏览器用例默认需要显式 `--ignored` 来使用本机已构建的 SDK 和已安装的浏览器。 [复验命令](../../sdk/platforms/web/README.md)

Swift/Kotlin 此后完成本地真实 Auth 联调。F6 4.7 继续跟踪宿主登录界面、其余平台适配及移动端设备验收。 [Swift/Kotlin 联调快照](TASK-SNAPSHOT-2026-12-03-f6-ffi-native-live.md) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
