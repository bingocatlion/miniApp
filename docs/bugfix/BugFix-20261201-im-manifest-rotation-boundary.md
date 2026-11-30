# IM 专用宿主的清单令牌轮换边界

清单和启动检查已经归 `miniapp-distribution`。轮换仍随 `diesel-backend` 注册，因此 PostgreSQL 和 ScyllaDB 两种 IM 源码包二进制都列出 `dist.manifest_token.rotate`。增加路由合同后，两种旧构建均复现失败。

轮换的 HTTP 模块、运行时和签名验证仓储入口统一随 `miniapp-distribution` 装配。IM 专用构建对该路径返回 404 / 1002，默认平台仍验证宿主及设备签名，并按现有规则更新令牌。公共设备注册继续在同一事务签发初始令牌，并以原 DTO 返回给已有 SDK。

实际 HTTP 合同使用有效的双签名调用轮换。关闭分发时检查响应和数据库中的原令牌。开启分发时检查有效期、前序令牌宽限、吊销以及旧设备密钥失效。源码包合同对两个宿主分别检查路由清单。 [HTTP 合同](../../crates/mp-server/tests/device_registration_route_postgres_contract_test.rs) [源码包合同](../../scripts/test/im-host-source-bundle-test.sh)

在 PostgreSQL 17.12 和 Redis 上验证默认平台构建与包含 ScyllaDB 适配器的 IM 专用构建。每个构建通过 3 项进程合同和 3 项路由合同。契约生成物一致性和依赖边界检查均通过。
