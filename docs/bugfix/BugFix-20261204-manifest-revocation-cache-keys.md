# 清单令牌撤销后的 Redis 失效

设备换钥和 R8 宿主封禁已在 PostgreSQL 撤销原清单令牌，Redis 中的旧绑定仍存活至到期。本地回归先确认两条路径的数据库写入和回滚行为，分别在 `R4 must evict prior hints before returning` 和 `a committed R8 job must evict the revoked manifest hint` 断言失败。

迁移 `0092` 从撤销写入返回受影响的未过期令牌摘要。设备换钥只处理目标设备，R8 只处理任务创建时点前属于目标宿主的凭据。原有数据库函数签名继续可用，R8 仍通过受限的 auth worker 执行。

数据库提交后，注册请求和 worker 等待精确 Redis 删键，失败或超时由数据库实时确认兜底。回滚保留缓存。R8 保留任务创建后签发的令牌及其他宿主的缓存。R7 暂停期间仍拒绝清单鉴权，恢复后可以继续使用有效的原令牌。
