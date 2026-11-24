# BF-20261124-03 · Rust CI 测试服务

覆盖率作业直接启动 workspace 测试，但集成测试要求 PostgreSQL、Redis 和 MinIO。默认作业独立维护一套服务配置，MinIO 启动参数与本地脚本分离。

两个作业改用 `scripts/migrate/test-env.sh run`，由临时环境启动并回收测试服务。覆盖率报告先上传，再执行 90% 改动行门禁，以便门禁失败时也能查看报告。

本地 workflow 配置和覆盖率阈值回归通过 4 例，YAML 通过解析。远端作业仍待 GitHub Actions 恢复后验证。
