# HTTP worker 阻塞线程上限

F3 分发长测中，三个 API 进程各达到 522 个线程。WAL 同步等待升高期间，API 进程的匿名常驻内存仍在增长，压测容器随后触发 OOM。每个 API 的 PostgreSQL 连接池最多使用 10 条连接。阻塞任务线程数由 Actix 根据硬件并行度确定。 [长测中断回执](../gates/evidence/f3-dist-20261205-launch-ticket-5g-oom/receipt.json)

可在 `[server]` 中设置 `worker_max_blocking_threads`，或通过 `APP__SERVER__WORKER_MAX_BLOCKING_THREADS` 覆盖。该值须为正整数，应用于每个 HTTP worker。配置在启动时校验，省略时使用 Actix 默认设置。

```sh
cargo test --locked -p mp-server --features redis-cache,tenant-audit --test config_load_test
```

修改前，零值通过配置加载，负向测试失败。修改后，配置合同 19 项通过，覆盖缺省配置、TOML、环境变量覆盖和零值错误。实际 `mp-server routes --json` 使用 0 时退出 1 并报告配置字段，使用 8 时正常输出路由。限额对实际吞吐和常驻内存的影响由后续容器压测核验。
