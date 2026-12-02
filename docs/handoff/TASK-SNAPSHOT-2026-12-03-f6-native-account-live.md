# F6 Rust SDK 真实本地 Auth 联调

本机测试启动实际 `mp-server` 进程，启用 `api,auth,worker` 并连接 Docker PostgreSQL 17 和 Redis。服务使用受限 PostgreSQL 登录与本地 KMS。测试为设备签名设置回环 Auth issuer，回环代理按部署边缘的行为传递无端口的规范 Host，保留生产 issuer 校验。通知 worker 只请求测试创建的回环邮件网关。

Rust SDK 实际完成宿主签名、Ed25519 设备登记与挑战、发码和注册。注册之后用真实分发服务的票据绑定应用。退出后旧应用句柄与票据失效。随后用同一账号完成口令登录和验证码登录。服务返回共享发码冷却的 1005 后，测试将已消费的注册挑战移过冷却窗口再发码，避免等待一分钟。

数据库回读验证一条平台原生账号、两条已消费验证码、六条已撤销设备会话，以及退出后的设备解绑。验证码经过生产通知 worker 解密后发送给回环网关，测试使用从网关收到的实际验证码。 [集成合同](../../crates/mp-server/tests/support/native_account_live.rs)

独立原生账号合同通过，包含该用例的分发凭据合同共 17 项通过，零跳过。Docker 测试环境在两次运行后均自动清除。

```sh
scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test -- --test-threads=1
```

本阶段验证 Rust SDK 与真实服务的联调。Web 后续完成了相同服务栈的验证。Swift 和 Kotlin 此前已通过回环夹具。F6 4.7 继续跟踪 Swift/Kotlin 的真实 Auth、宿主登录界面、其余平台适配及移动端设备验收。 [Web 联调快照](TASK-SNAPSHOT-2026-12-03-f6-web-native-live.md) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
