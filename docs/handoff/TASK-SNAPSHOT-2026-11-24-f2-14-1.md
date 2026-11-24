# f2 14.1 接入文档

- 已交付 `docs/server/README.md`。覆盖 catalog 路由挂载、租户事务、worker 注册、outbox 事务与限流策略。
- `cargo test --doc -p mp-server` 通过 5 个新示例。原有 Casbin 配置示例仍为 ignored。
- 14.1 的 CI 分组回归与修改行覆盖率作业尚未启动，OpenSpec 保留待验收。
- 默认测试和覆盖率作业共用 `scripts/migrate/test-env.sh`，报告在 90% 阈值检查前上传。配置和覆盖率计算共 4 例回归通过。见 BF-20261124-03。
