# 任务快照：f2-server-skeleton 12.5

- 日期：2026-11-05（Asia/Shanghai）
- 分支：`codex/f2-12-4-credential-limits`
- 进度：71/84；任务 12.1–12.5 完成，下一项 13.1 启动序列核验。
- 本次实现：Redis 限流后端显式报告不可用；启动连接失败和请求期失败均切换到进程内固定窗口。每实例额度按 `floor(全局额度 / MP_INSTANCE_COUNT)` 计算，响应额度头反映降级后的值；Redis 恢复后继续使用共享后端。
- 验证：TDD RED 已复现三实例配置下第 41 次仍返回 200；GREEN 验证启动失败与请求期故障都在第 41 次返回 429 / 1005、额度头 40。固定窗口边界单测通过。
- 回归验证：`scripts/migrate/test-env.sh run -- env CARGO_INCREMENTAL=0 cargo test -p mp-server --no-fail-fast`、`cargo clippy -p mp-server --all-targets -- -D warnings`、`cargo check -p mp-server --features redis-cache`、迁移锁、OpenSpec strict 与 diff 检查通过。
- 影响记录：`BF-20261105-01`，见 `BugFixIndex.md`。
