# DuckDB 静态编译与 SDK 的 SHA-2 锁定冲突

## 现象

为 DuckDB 1.20000.1 启用 `json` 后，Cargo 无法解析 workspace。该 feature 打开 `bundled`，而 `libduckdb-sys` 的构建脚本要求 `sha2` 0.11 稳定版。SDK 的 `iroh-base` 0.98.0 精确要求 `sha2` `0.11.0-rc.5`。

## 修复

将 `duckdb` 和 `libduckdb-sys` 锁定为 1.20000.0。该绑定的 `bundled` 编译无需引入稳定版 `sha2`，`json` 将 JSON 扩展编入原生库。静态引擎报告 `v2.0.0-dev88614`，源码提交 `d54cbbe3df` 与 DuckDB `v2.0.0` 标签一致。Cargo 清单的最低绑定版本对应 DuckDB 2.0，符合已生成文件的存储格式。 [DuckDB 发布源码对照](https://github.com/duckdb/duckdb/compare/d54cbbe3df...v2.0.0) · [DuckDB 存储格式](https://duckdb.org/docs/stable/internals/storage)

## 防回归

在 Rust feature 图中核对 `json` 与 `bundled`，用原生动态链接的 DuckDB 2.0.0 创建测试文件。静态构建读回事件和水位并追加一条记录，原动态库能重新读出两条记录和新水位。最终锁文件下的双后端严格契约通过 20 项。
