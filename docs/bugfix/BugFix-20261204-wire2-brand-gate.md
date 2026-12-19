# BF-20261204-WIRE2-BRAND-01 · Wire2 兼容性与 SDK 品牌门禁

仓库扫描报告 979 条命中。五份 Wire2 兼容性夹具中包含冻结的协议名和来源路径，前端锁文件中的七条命中来自 npm 的 `agent-base` 依赖。SDK 门禁同时漏查了任务 1.4 要求的 Vben。

按文件和匹配词为协议夹具及依赖锁定登记例外。品牌扫描在 `sdk/` 加入 Vben，并在 Rust 的品牌作业执行契约测试。回归在修改前分别复现 980 条命中和 SDK Vben 零命中，修改后仅报告故意加入的违规内容。

六项仓库卫生测试通过，原始 CI 扫描命令输出 `brand-check: clean`，SDK 跟踪文件旧品牌扫描零命中。GitHub 的 `rust.yml` 处于手动停用状态，F6 1.4 的远程 CI 回执待验收。 [Wire2 夹具来源](BugFix-20261125-wire2-test-fixtures.md)
