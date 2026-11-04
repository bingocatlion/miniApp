# BF-20261104-01：AWS Smithy 锁定版本组合无法编译

## 症状

在 Rust 1.96.0 下编译 `mp-server` 测试目标时，依赖 `aws-runtime` 的 SigV4 event-stream 分支报 E0282：`DeferredSignerSender::send` 的泛型参数无法推导。失败发生在项目代码与测试代码编译之前。

## 根因

`mp-server` 的 AWS SDK 直接依赖使用兼容版本范围。Cargo.lock 解析出的 AWS SDK、runtime、sigv4 和 eventstream 版本组合与只读上游仓库当前锁定组合不同，导致 `send(Box<dyn ...> as _)` 类型无法推导。

## 修复

将锁文件中的相关 AWS SDK / Smithy 组件恢复为已在上游锁定并验证的兼容组合：`aws-config 1.8.12`、`aws-sdk-s3 1.119.0`、`aws-runtime 1.5.17`、`aws-sigv4 1.3.7`、`aws-smithy-eventstream 0.60.14`，以及对应的 SSO / STS 版本。

## 回归验证

`CARGO_INCREMENTAL=0 cargo test -p mp-server --lib --no-run --locked` 编译通过；随后 `CARGO_INCREMENTAL=0 scripts/migrate/test-env.sh run -- cargo test -p mp-server` 全量通过。
