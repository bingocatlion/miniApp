# 便携 IM 启动装配的 Open 面 feature 回归

专用 IM G2 的便携路由与兼容宿主两项作业在编译 `mp-server` 时报告 `E0425`。Open 面是否纳入服务的局部变量原先只在 `miniapp-sdk-oauth` 下声明，随后被 Diesel 的 JWKS 装配条件引用。Rust 宏 `cfg!` 生成为常量表达式，表达式中用到的变量仍须解析。 [失败运行](https://github.com/bingocatlion/miniApp/actions/runs/47583396865)

将服务面选择放到 Diesel 的共同编译范围。JWKS 仍按独立的 WellKnown 服务面搭建，平台 OAuth 和 Open 对 JWKS 的依赖仍由 `miniapp-sdk-oauth` 启用。IM 便携构建继续只注册所选的设备、凭据和 IM 入口。 [启动代码](../../crates/mp-server/src/main.rs)

本机用 `diesel-backend,im` 复现编译失败。修复后，真实 CLI 路由目录和 OAuth feature 合同 4 项通过。以 `diesel-backend,im,mq-nats` 运行 IM 兼容宿主账号合同 29 项通过，覆盖 G2 的另一处失败入口。便携依赖门禁通过。 [验收回执](../gates/evidence/f5-local-im-portable-open-bootstrap-20261206/receipt.json)

首次推送启动修复时，IM G2 的路径过滤遗漏了 `crates/mp-server/src/main.rs`，因此没有触发该工作流。补充精准的启动入口路径。现有工作流合同扩展后在旧配置上失败，修复后 19 项合同通过。 [触发条件](../../.github/workflows/im-g2.yml)
