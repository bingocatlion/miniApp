# f2 13.3 指标目录

- `/metrics` 从请求和 worker 的真实运行记录导出四个平台指标家族。合同测试触发带业务码的请求，并检查租约、tick 错误和 outbox 积压样本。
- `metrics_catalog_test`、`monitoring_endpoint_test`、`log_leak_test` 共 6 例通过。另用独立 PG17 实例完成 `mp-server --lib` 332 例。
- OpenSpec 73/84。13.2 待远端泄漏扫描，下一项 13.4。
