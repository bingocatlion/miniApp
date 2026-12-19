# 租户审核裁决校验验收

2026-12-04 完成 OpenSpec `mvp1-console-write-backend` 2.1。仓储在租户事务中解析目标，以小程序、版本、审核单的顺序持锁，并在持锁后复查记录关联及租户范围。裁决使用已保存的模板项，客户端按项键提交答案。

| 受限 PG17 登录验证 | 结果 |
| --- | --- |
| 跨租户、平台阶段、审核单与版本的租户不一致 | 返回 1002，无目标修订详情 |
| 领取人与提交人 | 非领取人返回 3204，提交人自审返回 3202 |
| 修订 | 当前领取人提交旧修订时返回 3901，附真实当前修订 |
| 审核清单 | 缺必填项、错误类型及试图提交模板元数据时返回 1001 |
| 驳回原因 | 去掉首尾空白后 9 字返回 1001，10 字通过 |
| 原始记录 | 每类拒绝后读回小程序、版本和审核单完整行，值保持原样 |

RED 在已迁移的本地 PG17.12 上触发 `not implemented: prepare a scoped tenant review decision`。GREEN 包含 1 项覆盖上述情境的审核合同、5 项小程序元数据合同及 4 项发布快照合同。CI 脚本与测试目标选择 22 项通过。

实库使用继承 `mp_review_app` 和 `mp_miniapp_app` 的非所有者登录，开启 RLS，并通过 `TenantTx` 传入租户上下文。通过校验时返回包含标准化拒绝原因和已合并答案的模板快照。审核裁决与版本推进写入由 2.2 实现。

```sh
cargo test --locked -p mp-server \
  --test tenant_review_decision_postgres_contract_test \
  --test dev_app_metadata_postgres_contract_test \
  --test release_snapshot_postgres_contract_test
```
