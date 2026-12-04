# F3 清单令牌正缓存与轮换失效

2026-12-04 完成 OpenSpec F3 任务 11.1，进度 69/78。

Redis 在部署命名空间下按令牌摘要保存租户、宿主、设备和到期时间，有效期取 60 秒与剩余有效期的较短值。数据库迁移 `0091` 增加受限的绑定确认函数。缓存命中时仍核对数据库的真实状态，跳过完整归属解析。Redis 缺失或内容失配时按摘要进行完整鉴权。

两个本地 API 进程共享正缓存。在冷查询函数权限暂时撤下后，已缓存凭据仍从任一实例通过绑定确认完成鉴权。跨实例核验暂停期间的 3301、解封后使用原令牌、已吊销令牌的 3404 及旧键清理。轮换提交后按精确键清除旧令牌提示，失败回滚保留缓存，并保留测试中的其他键。

从上一提交 `363d9b7d` 的 91 条核心迁移增量升级，往返 92 条核心迁移后 2,746 行数据库结构指纹一致。主动清除其他撤销入口的清单、访问令牌及设备会话缓存由 F3 9.3 继续验收。

本地 Docker 合同测试 20 项通过。5 项需要端侧产物的既有用例按原标记跳过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test manifest_token_repository_postgres_contract_test \
  --test device_registration_route_postgres_contract_test --no-fail-fast -- --test-threads=1
MP_PREV_RELEASE_REF=363d9b7d scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh
```
