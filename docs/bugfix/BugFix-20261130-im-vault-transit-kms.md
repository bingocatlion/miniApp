# 独立 IM 接入 Vault Transit

## 复现

平台配置 `KMS_BACKEND=vault` 后，预发模式返回 `BackendUnavailable`。独立网关只识别本地文件包装，无法打开由 Vault 加密的宿主推送凭据。Auth 启用 IM 凭据签发时还需要一个可用的设备证书签名密钥。

## 修复

- 平台和独立网关共享 Transit 客户端，以完整包装引用绑定加密和解密请求。发布配置要求 HTTPS，支持指定私有 CA，禁止重定向。
- Auth 从 Transit 取得指定版本的 Ed25519 公钥，并请求同一版本签名。服务继续验证签名后才返回证书。
- 独立网关以单独的 Secret 装配推送解密权限。设备令牌使用原有 Vault KV 权限。 [运行示例](../detailed-design/ops/deployment.md#vault-transit)

## 验证

- 配置回归从 `Vault KMS unavailable: Some(BackendUnavailable)` 转为通过。内核套件 25 项和配置合同 15 项通过，覆盖发布模式的 HTTPS 要求和非法配置。
- 真实 Vault 1.21.4 已将签名密钥轮换到版本 2，Auth 使用固定版本 1 签出可验证的设备证书。独立 Auth、双 WSS、PG17.12 和 Redis 合同同时通过跨节点收发及五条 PTS 补差。
- Vault 解密令牌无法调用加密接口。控制台以独立写入权限提交密文，独立网关读取并解封自己的宿主凭据。控制台与外推仓储合同 16 项通过，包含其中一项真实 Vault 合同。部署清单合同 5 项通过。
