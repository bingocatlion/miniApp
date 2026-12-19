# 租户审核裁决事务验收

2026-12-04 完成 OpenSpec `mvp1-console-write-backend` 2.2。同一个租户事务推进审核单和版本，并保存审计、搜索和分析 outbox。订阅该事件的生产及沙箱 OAuth 客户端各获一条 Webhook 记录，提交人和组织 Admin 或 Owner 的站内通知与邮件同时入队。

租户审核通过后沿用提交时记录的审核模式。两级模式用已规定的 xxHash64 与套餐比例决定是否抽审。命中时创建独立的平台模板快照，清除模板中的答案，应用平台 SLA，将通知发给有效的平台复核账号。

| 本地 Docker PG17.12 验证 | 结果 |
| --- | --- |
| 单级通过 | 审核修订 4 → 5、版本修订 7 → 8，版本进入 approved，有批准时间 |
| 驳回及订阅过滤 | 审核和版本进入 rejected，保存原因及答案。未订阅的沙箱客户端无 Webhook 记录 |
| 平台抽审 | 租户将当前设置调为 tenant_only 后，既有两级模式快照仍触发抽审。创建平台待办及独立清单，按配置设置 12 小时期限，与版本一起提交 |
| 副作用失败 | 搜索 outbox 实际拒绝插入，读回审核单、版本、审计及所有队列均保持原值 |
| 同修订并发 | 故障解除后两个数据库事务竞争，单笔成功，另一笔返回 3901 和已提交修订 5 |

RED 在本地数据库触发裁决写入未实现桩。最终审核 4 项、分析 outbox 3 项、搜索 outbox 1 项全部通过。运行连接为受 RLS 约束的服务角色。测试验证通知与 Webhook 入队，外部投递由对应 worker 负责。租户 HTTP 路由及幂等回执由 2.3 验收。

```sh
cargo test --locked -p mp-server \
  --test tenant_review_decision_postgres_contract_test \
  --test analytics_outbox_postgres_contract_test \
  --test search_outbox_postgres_contract_test
```
