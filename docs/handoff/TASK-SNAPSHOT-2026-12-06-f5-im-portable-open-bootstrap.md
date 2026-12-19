# F5 独立 IM 宿主构建恢复

IM G2 的便携路由和兼容宿主作业均在编译时报告 `E0425`。本机用同一组 `diesel-backend,im` 复现。修复后，Open 服务面选择随 Diesel 装配编译，平台 Open 和 OAuth 路由继续由 `miniapp-sdk-oauth` 控制。 [故障与处理](../bugfix/BugFix-20261206-im-portable-open-bootstrap.md)

便携和默认平台路由各 4 项通过。使用相同 feature 构建的宿主测试二进制复跑兼容作业的全部 9 组过滤，402 项通过，无跳过。IM 宿主与独立网关的迁移依赖边界通过。 [机器回执](../gates/evidence/f5-local-im-portable-open-bootstrap-20261206/receipt.json)

IM G2 过滤规则补齐 `crates/mp-server/src/main.rs`。新增断言在旧工作流上复现漏触发，更新后工作流合同 19 项通过。

本机桥 fixture 通过 6 项测试，生成物与事件目录一致。小程序 SDK 重新构建后，29 项功能测试和 CommonJS 入口通过。ESM 核心、全量分别为 4,136、16,010 字节，CommonJS 核心、全量分别为 4,275、17,674 字节，均符合 gzip 预算。

仓库级 Actions 原先处于启用状态，`sdk.yml` 单独禁用。本轮恢复该工作流，GitHub API 确认其状态为 `active`。性能基线评审稿已补入最近的 10,000 连接复测，草稿的改动范围仍为基线 JSON。 [评审稿](https://github.com/bingocatlion/miniApp/pull/2)
