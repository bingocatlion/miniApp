# F6 11.3 SDK 综合测试迁移

迁移源为用户提供的 `zymi-windows` 仓库中保留的 ACP 初次导入提交 `1d80100`。原套件的 35 条 Rust 测试均有逐项处置记录。新的 `comprehensive-tests` 入口直接运行已有 MP 服务与 SDK 合同，沿用各测试原有的包、feature 和夹具。 [迁移清单](../../sdk/tests/comprehensive/README.md)

集成组调用真实 SDK OAuth、PG 文件发布和双宿主 Wire2 合同。SDK 组调用分片上传、续传、下载、设备绑定单飞、取消语义和原生绑定合同。性能组复核已归档的 Android 和 iOS 主线程结果。独立 IM 基座依赖检查通过。

迁移中验证了两个会影响验收的边界。Cargo 的筛选器可以在没有匹配用例时正常退出，综合入口要求每条合同都返回明确的通过结果。PostgreSQL URL 解析器可能将回环 IPv4 表示为域名，入口按实际 IP 判断回环并拒绝主机重定向。 [综合测试入口](../../sdk/tests/comprehensive/tests/contracts.rs)

编译与运行同时进行曾触发 G4 的 120 秒运行时超时。综合入口先生成 G4 客户端，再启动 Wire2 验收计时。双宿主合同逐项校验在线位置 1–2、断线补齐位置 3–7 及 PTS 增量 5。 [Wire2 合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)

标准 Docker 夹具运行 `cargo test --locked -p comprehensive-tests` 全绿，5 项通过，零失败、零忽略。综合入口验证了 14 个指定的 Cargo 合同。Rust CI 夹具静态验证 19 项通过。F6 11.3 已关闭，F6 进度更新为 61/73。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
