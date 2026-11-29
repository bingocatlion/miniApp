# BF-20261129-101 · IM 编译关闭时的 HTTP 回退

默认构建此前仅为已登记的 IM 发送方法提供 3800。请求 `/v1/open/im` 或 `POST /v1/open/notify:send` 时，两个新增回归用例分别复现 HTTP 404 和业务码 1002。

Open API 使用独立的 `/im` 子 scope 处理路径及其下级路径。通知发送通过契约定义的独立路由返回同一 `ImDisabled` 错误。现有凭据入口沿用 OAuth 错误中间件。相邻的 `/v1/open/imitation` 仍由 Open API 的通用回退处理。

默认构建和启用 `im` 的构建各通过 6 项严格回归。启用时，缺少设备凭据的 OAuth 请求返回 401 和 1102。默认服务二进制的 `routes --json` 继续排除这三个 IM 契约方法。Cargo 普通及构建依赖树无 `mp-im-protocol`。

已把该目标接入 IM CI 矩阵。GitHub Rust workflow 处于手动禁用状态。工作流结构检查和 6 项 CI 夹具测试通过。完整 actionlint 在变更前后均报告相同的 3 条 ShellCheck 提示。

F5 1.2 的独立 crate 装配继续由 1.1 和 1.2 跟踪。
