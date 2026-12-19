# 原生账号登录失败时间

本地路由合同将 Auth 时钟推进到账号解锁时刻。随后同一账号第五次登录失败仍返回 1100，预期要求验证码并返回 1104。PostgreSQL 的共享更新触发器在覆盖 `updated_at` 后，Auth 将刚记录的失败识别为五分钟以前的事件，反复重新计数。

核心迁移 0062 增加 `mp_auth.sign_in_throttle.last_failed_at`。原生登录以 Auth 时钟记录和计算本次失败，旧数据可以回退到原有时间。数据库通用 `updated_at` 继续用于行修改时间。 [回归合同](../../crates/mp-server/tests/native_login_postgres_contract_test.rs)
