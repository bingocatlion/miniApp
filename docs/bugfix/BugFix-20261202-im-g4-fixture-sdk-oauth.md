# 双宿主 IM 验收的 SDK OAuth 夹具

源码包联调的前五项进程合同通过。双宿主 SDK 经 `AppSession.im()` 打开 IM 时返回 `1002`。使用同一组导出二进制重跑，以及改用兼容宿主入口，均可复现。

平台授权码及设备令牌处理器由 `miniapp-sdk-oauth` 控制。源码包测试脚本和 ScyllaDB 平台合同使用 `--no-default-features` 编译工作区测试宿主，原先漏配该特性。两端 SDK 在兑换 IM 凭据前需要平台授权码及设备令牌，请求落到未挂载路由。

脚本和 ScyllaDB 平台合同现在只为工作区测试宿主启用 `miniapp-sdk-oauth`。双宿主使用该宿主签发的 SDK 令牌，并向源码包中的 Auth 兑换 IM 凭据。导出 Auth 的路由和生产依赖检查继续覆盖分发与小程序 OAuth 边界。

## 复现和检查

```sh
node --test scripts/ci/rust-ci-fixtures.test.mjs
bash scripts/test/im-host-source-bundle-test.sh --runtime
```

运行第二条命令前，设置指向本机隔离实例的 `DATABASE_URL` 和 `MP_TEST_REDIS_URL`。运行时脚本校验导出路由，搬移源码目录，然后用包内迁移工具、Auth 和 WSS 网关执行联调。测试特性回归在旧脚本上以 `bundle checkout fixture needs SDK grant routes` 失败，修复后 CI 夹具套件 16 项通过。

在本机 PostgreSQL 17.12 与 Redis 上，源码包运行态合同 6 项通过。`gatewayMode=packaged` 回执验证在线位置 1–2、重连补齐位置 3–7，PTS 增量为 5。兼容宿主双 SDK 合同也通过，核对相同位置和实际连接的 WSS 地址。 [本机回执](../gates/evidence/f5-local-source-20261202/receipt.json)
