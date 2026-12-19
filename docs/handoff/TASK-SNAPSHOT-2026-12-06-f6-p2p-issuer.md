# P2P 签发公钥校验与宿主错误回归

使用本机 PostgreSQL 17.12、Redis 7.4.12、实际 Auth 签发和 Wire2 会话复现。测试通过受控 JWKS 响应撤下当前证书的签发公钥，SDK 拒绝证书并返回协议层的 `Auth("P2P device authentication failed")`，触发宿主诊断断言。应用会话现在在证书验证返回处调用已有的宿主错误转换。证书身份查询和原生监听共享这一入口。 [SDK 实现](../../sdk/core/src/im/session.rs)

本机实测覆盖三个状态。当前公钥通过，撤下公钥后返回宿主认证失败，恢复公钥后同一证书再次通过。连同证书登记、续期、失效和邮箱回归，共 **15 项通过**。工作流配置与测试清单共 **27 项通过**。启用 `p2p-iroh` 的原生 SDK 绑定也通过编译检查。

专用 IM G2 新增上述 SDK 证书合同。SDK 错误转换、应用会话、证书校验和公钥请求变更均可触发门禁。本轮验证使用本机运行命令。实体双设备和 Harmony 界面依然由对应阶段验收。 [IM G2 工作流](../../.github/workflows/im-g2.yml) [F6 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

```bash
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh \
  --label im-p2p-issuer --skip-pattern '[Ss]kipping|^running 0 tests$' -- \
  cargo test --locked -p mp-server --features im,redis-cache \
  --test im_platform_device_id_postgres_test -- --exact should_register_a_certified_p2p_endpoint_from_the_bound_sdk \
  --nocapture --test-threads=1
```
