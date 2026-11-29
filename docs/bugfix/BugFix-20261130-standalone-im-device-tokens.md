# 独立网关设备推送令牌

独立 Auth 签发的平台设备凭据能在独立 WSS 网关完成 Noise 认证。该通道调用 `account.registerDevice` 时返回 1005，因为网关尚未注册两个 Account 设备令牌方法。

`mp-im/push-tokens` 提供共享的 Account RPC、密文封装、Vault 密钥提供者和端点变更规则。独立入口注入平台授权校验和 PostgreSQL 仓储。兼容入口沿用原租户映射检查、同设备账号查询与原生后端，只将 RPC 和变更逻辑交给共享模块。平台授权复核读取 Wire2 当前授权引用，端点变更按认证租户、应用、账号和设备执行。

登记和轮换沿用现有 AES-256-GCM 密文格式与端点版本。重复登记可读回原版本，旧版本无法删除现有关系。当前设备解绑即使遇到 Vault 不可用也可按版本执行。预发清单支持从可选 Secret 读取 Vault 参数。

实库回归使用独立 Auth、双独立 WSS 网关、PostgreSQL 17.12、Redis 和本地 Vault KV v2 HTTP 夹具。验证密文和所有者、重复登记、CAS 拒绝、跨账号隔离及同令牌重新登记后的版本递增。接收端切换到未配置密钥的节点后，登记返回 503 并保留端点。解绑当前设备后，所有者索引查不到该关系。兼容入口的 PostgreSQL 两宿主轮换和退出合同也通过。 [端点协议与示例](../detailed-design/services/mp-im.md#7-部署与运行) · [预发配置](../detailed-design/ops/deployment.md#独立-im-网关)
