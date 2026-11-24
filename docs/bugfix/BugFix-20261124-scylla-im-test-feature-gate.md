# BF-20261124-01 · Scylla 测试目标的 IM 门控

`cargo check -p mp-server --all-targets --features scylla-backend,redis-cache,mq-nats,search-typesense,otel` 报 E0432。租户映射仓储属于 ab_im，`scylla-backend` 单独构建无法导入该类型。

测试目标现在要求 im 与 scylla-backend。Scylla CI 作业分两组，并读取 Cargo metadata 选择当前组能运行的测试。默认 Scylla 组选 5 个目标，携带 IM 的组选择 14 个目标，包括租户映射合同。用例内容保持原验收范围。

目标选择 RED 复现未匹配到 infix，GREEN 三例通过。远端 CI 沿用 3.5 门禁。
