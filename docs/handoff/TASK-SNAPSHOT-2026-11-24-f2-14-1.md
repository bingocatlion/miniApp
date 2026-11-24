# f2 14.1 接入文档

- 已交付 `docs/server/README.md`。覆盖 catalog 路由挂载、租户事务、worker 注册、outbox 事务与限流策略。
- `cargo test --doc -p mp-server` 通过 5 个新示例。原有 Casbin 配置示例仍为 ignored。
- 14.1 的 CI 分组回归与修改行覆盖率作业尚未启动，OpenSpec 保留待验收。
- 默认测试和覆盖率作业共用 `scripts/migrate/test-env.sh`，报告在 90% 阈值检查前上传。配置和覆盖率计算共 4 例回归通过。见 BF-20261124-03。
- 初次本地差异覆盖率为 83.4%（1332/1598）。补上实际 app 角色的 outbox 写入和回滚、各中继身份、框架错误日志、主体分类和限流清理等验证。新增用例所在的中间件 32 例及日志/outbox 8 例全部通过。
- 补充用例后，以 `origin/master` 为基线，本地 mp-server 改动行覆盖率 93.3%（1589/1704），通过 90% 阈值。覆盖率跑测 976 通过、0 失败、1 个既有 ignored。远端 workspace 覆盖率作业仍待运行。
