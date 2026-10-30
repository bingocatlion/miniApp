## 变更说明

<!-- 关联 OpenSpec change 与任务编号，例如 f1-engineering-foundation 任务 3.1 -->

## RED

<!-- 先写的测试与失败输出（AI-TDD §2）。pr-check 要求本段非空。 -->

## GREEN

<!-- 实现后的全量测试输出。pr-check 要求本段非空。 -->

## 检查清单

- [ ] RED 证据（失败输出）与 GREEN 全量输出贴在 PR（AI-TDD §2）
- [ ] 新 / 改接口已更新 `api/catalog.md` 并重新生成（`catalog-drift` 绿）
- [ ] 新表带 `tenant_id NOT NULL` 或登记 RLS 豁免；仓储契约测试含未设租户用例
- [ ] 新迁移已写锁；无 contract 类语句
- [ ] 新日志字段已分类（A/B/C/D）；凭据字段 `Secret<T>`
- [ ] 新指标 / 告警已登记 `ops/observability.md`
- [ ] 新限制值已登记 `nfr/slo-capacity-limits.md` §4 并标默认值
- [ ] 改动受控契约路径时已附 ADR（`adr-check`）
- [ ] `fix` 类提交已更新 `BugFixIndex.md`
