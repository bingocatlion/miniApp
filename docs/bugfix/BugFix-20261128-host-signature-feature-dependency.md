# 无默认 feature 构建缺少宿主签名库

宿主签名算法迁到 `mp-kernel` 后，服务端保留了始终可用的公共签名接口。Cargo 仍把该库列在 `diesel-backend` 中。执行 `cargo check --locked -p mp-server --no-default-features` 时，编译器在公共签名模块报告四处 E0433。

将共享内核设为服务端基础依赖。数据库验签中间件仍按 `diesel-backend` 编译，其专用的查询字节解码导入也使用同一配置条件。

用无默认 feature 的构建确认公共签名入口可见。用 `cargo test --locked -p mp-kernel` 核对原有 Host Key 及签名向量。
