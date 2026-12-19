# 原生宿主模块选择

Swift 和 Kotlin 的宿主构造器此前使用编译时默认模块，桥注册也读取编译时模块清单。Rust 内核已经支持每个 SDK 实例选择模块，但 UniFFI 未暴露此配置。关闭 IM 时还需要丢弃该实例的应用 Wire2 配置，避免就绪检查及退出流程读取闲置配置。

`MpSdkBuilder.setModules` 将枚举列表归入内核 `ModuleSet`，重复模块按集合合并。默认启用制品支持的模块，空列表保留认证基础服务。首次构建成功后配置固定。未编译的模块和缺少 IM 的 P2P 配置在创建存储前返回 `9012`。桥握手和原生注册共用实例已启用的模块。 [原生接口示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的宿主模块选择)

原生绑定回归覆盖重复选择、空列表、构建失败后的重试、成功后的状态固定以及关闭 IM 时跳过闲置的 Wire2 配置。本地 PostgreSQL 和 Redis 合同确认，带 `file` 能力的真实启动票据在宿主关闭 File 时访问文件仍返回 `9012`，默认配置下直传和上传队列正常。 [绑定回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [本地合同](../../crates/mp-server/tests/support/native_account_files.rs)
