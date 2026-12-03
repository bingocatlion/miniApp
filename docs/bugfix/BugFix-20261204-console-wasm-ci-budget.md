# 控制台 WASM 发布体积门禁

原 CI 用 debug 构建扫描路由，gzip 体积只写日志。现在发布构建先运行 Binaryen 优化，然后调用同一检查脚本验证三面的路由和 gzip 预算。三份产物通过后才复制到输出目录。失败时状态码为 1，JSON 和作业摘要仍保留各面结果。 [构建说明](../detailed-design/sdk/console-sdk.md#9-构建矩阵)

测试使用有效的 WASM custom section 体积样本。负向验证把附加段加到租户发布产物的副本。在本地 Linux Node 22 上测得 399,856 字节，超过 380,000 字节且保留原路由，检查失败并生成报告。完整构建负向测试也确认超限时输出目录没有制品。脚本报告 gzip 压缩级别及 zlib 版本，便于复现不同运行时的测量。 [检查用例](../../sdk/scripts/check-console-wasm.test.mjs)
