# 小程序独立部署与 IM 导出依赖

小程序业务库已有依赖检查。实际负责部署的 `mp-server` 组合只检查了平台包存在，模拟加入 IM 运行时后原门禁仍退出 0。新增种子 ZIP 后，从 `1135f6ff` 导出的 IM 清单和锁文件还保留该依赖。

门禁显式解析 `miniapp-distribution,miniapp-sdk-oauth` 的生产与构建依赖，拒绝 IM 运行时和协议库。IM 导出器随分发 feature 移除种子 ZIP 依赖。

六种真实 Cargo 图和 16 项 CI 夹具合同通过。独立小程序宿主在本机仅应用 57 条 Core 迁移，设备注册、启动检查、清单和签名下载均返回 200，IM 凭据返回 404 / 3800。搬移后的导出目录通过兼容宿主与独立网关的锁定 Cargo 解析及 `cargo check`。 [本机回执](../gates/evidence/platform-only-1135f6ff/receipt.json)
