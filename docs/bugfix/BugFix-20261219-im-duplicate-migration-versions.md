# BF-20261219-IM-278 原生 OTP 迁移使用重复 Diesel 版本

## 现象

在全新 PostgreSQL 数据库执行 core 和 im 迁移时，`native_otp_retention` 先于 `native_otp_challenge` 建表，因 `mp_auth.native_otp_challenge` 不存在而失败。

## 根因

Diesel 从迁移目录第一个下划线之前提取版本。`native_otp_challenge` 和 `native_registration_mail` 都使用 `2026-12-03-000060`，`native_login_mail` 和 `native_otp_retention` 都使用 `2026-12-03-000061`。重复版本会让后一个目录被跳过或排序失真。

## 修复

将邮件和 OTP 保留迁移改为 `000060a`、`000061a` 前缀，保持挑战表、邮件模板、登录邮件和保留索引的依赖顺序。同步更新锁清单，并让索引正向和回滚语句具备幂等性。新增迁移合同测试，阻止 native OTP 迁移再次出现重复版本并检查挑战表先于保留索引。

## 验证

- `node scripts/migrate/lock.mjs check`，342 个文件通过。
- `cargo test -p mp-migrations --test migration_lock_contract_test --no-default-features`，2 项通过。
- `scripts/migrate/test-env.sh` 在全新 Docker PostgreSQL 17 中完成 107 个 core 和 64 个 im 迁移。
