# IM 源码迁移依赖门禁

专用 G2 的依赖检查原先只覆盖 PostgreSQL 兼容宿主、默认平台和小程序库默认构建。独立网关断言位于停用的通用 Rust 工作流。两个 IM crate 组合构建和小程序 SDK OAuth 的依赖图没有对应断言。

门禁检查五种 Cargo 生产与构建依赖图。兼容宿主、独立网关和组合 workspace 拒绝小程序、分发及 SDK 包。独立网关也拒绝 `mp-server`，启用 SDK OAuth 的小程序库拒绝 IM 基座、协议和宿主。默认平台仍须解析小程序与分发包。 [门禁脚本](../../scripts/test/im-host-dependency-boundary.sh)

新增回归先确认原脚本接受了包含 `mp-server` 的独立网关依赖图。更新后五种真实依赖图和 21 项 CI 合同通过。用 `d710ce3b` 打包的独立 workspace 也通过两项锁定 Cargo 解析，覆盖独立网关及组合迁移。此次源码包验证执行依赖解析。 [回归用例](../../scripts/ci/rust-ci-fixtures.test.mjs)

2026-12-02 增加小程序独立部署组合的反向门禁。原脚本接受含 IM 运行时的模拟平台依赖图，补齐后拒绝 IM 运行时和协议库。IM 导出清单同时移除小程序播种新增的 ZIP 依赖，避免该依赖进入导出锁文件。 [当日回归](BugFix-20261202-miniapp-im-build-boundary.md)
