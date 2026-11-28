# f2 13.2 请求日志

- 分支 `codex/f2-12-4-credential-limits`。
- 服务复用共享 JSON 脱敏层。登录合同测试注入请求体、查询和请求头模拟凭据，检查访问日志关联 ID、业务码以及泄漏命中为零。
- 启动配置的 JWT、数据库连接串和 S3 凭据以 `Secret<T>` 保存。接入点通过 `expose()` 显式获取原值。
- 本地 `log_leak_test` 1 例和 CT-27 3 例通过。远端 Actions 检查注释确认账单或支出上限导致作业无法启动，13.2 复选框待远端验收。
- 下一阶段为 13.3。指标目录合同测试已进入 RED。
- 补充清单访问测试，核对 catalog 的 appId、小程序引用、已验证身份的 HMAC 以及 W3C trace ID。缺陷记录 BF-20261124-04。
- 2026-11-28 主契约生成器已同步生成和检查日志字段表。RED 复现主生成器缺少该产物，GREEN 验证合同 hash、PKCE 验证器脱敏及账号字段 HMAC。 [修复记录](../bugfix/BugFix-20261128-log-fields-catalog-drift.md)
