# SDK 综合测试

运行 `cargo test --locked -p comprehensive-tests` 前，将 `TEST_DATABASE_URL` 指向一次性的本机 PostgreSQL。仓库的 Docker 夹具可自动准备和回收测试服务。

```bash
scripts/migrate/test-env.sh run -- cargo test --locked -p comprehensive-tests
```

套件执行当前 SDK 和服务端合同。OAuth、文件发布和双宿主 IM 使用仓库已有的迁移、数据库及 Auth 夹具。SDK 文件合同使用真实回环 HTTP 和 SQLite。Rust 端调用生成的 UniFFI 接口并检查 Swift、Kotlin 声明。移动性能项复核已归档的设备测量。每条选中的合同均须实际运行并通过，Cargo 的零用例成功退出会被拒绝。

## 上游迁移清单

上游原始树来自本机 `zymi-windows` 的 `1d80100`，后续 `e4d8787` 的调整集中在项目命名及环境默认值。下表逐项记录原套件的 35 条 Rust 测试。

### 集成与旧后端客户端

| 原用例 | 迁移结果 |
| --- | --- |
| `test_backend_client_authentication` | 用真实 SDK OAuth 的授权码签发、消费、刷新轮换和重放撤销替换合成令牌。 |
| `test_backend_client_file_operations` | 用 PG 文件发布、删除态拒绝、SDK 分片上传及字节下载替换旧 bucket 模拟。 |
| `test_backend_client_messaging` | 用真实 Auth、WSS、两个宿主的收发与断线补齐替换内存消息。 |
| `test_integration_test_suite` | 综合入口要求所有指定合同通过。旧用例只要求模拟结果覆盖四个平台标签且至少一项成功。 |
| `test_real_backend_client_creation` | 移除旧 HTTP 客户端构造断言。当前入口校验本机数据库夹具。 |
| `test_real_backend_authentication` | 移除旧账号注册登录接口和可吞掉失败的忽略用例。真实 SDK OAuth 合同必须通过。 |

### 跨平台一致性

| 原用例 | 迁移结果 |
| --- | --- |
| `test_cross_platform_authentication_consistency` | SDK 与真实 Auth 合同验证设备绑定和凭据轮换。移除四个同构模拟实例。 |
| `test_cross_platform_file_operations_consistency` | 执行 SDK 上传、下载和服务端发布合同。 |
| `test_cross_platform_error_handling_consistency` | 执行强类型 UniFFI 错误返回合同。 |
| `test_cross_platform_callback_consistency` | 核对 Swift 和 Kotlin 都生成日志回调，双宿主 IM 合同核对真实消息补齐。 |
| `test_cross_platform_async_patterns_consistency` | 核对生成的异步签名以及关闭一个宿主只取消其请求。 |
| `property_cross_platform_file_data_consistency` | 用真实 multipart 及下载内容检查替换把数据写入同构内存映射的属性。 |
| `property_cross_platform_auth_state_consistency` | 用授权码重放、真实续期和请求取消替换合成登录状态。 |
| `property_cross_platform_config_consistency` | 用生成签名与原生 Store 后端校验替换旧缓存参数映射。 |

### 性能

| 原用例 | 迁移结果 |
| --- | --- |
| `test_ffi_benchmark` | 移除固定休眠模拟的 FFI 计时。复核真实移动 SDK 主线程基线。 |
| `test_file_operation_benchmark` | 移除固定休眠模拟的文件基准。保留实际上传、续传和下载行为验证。 |
| `test_startup_benchmark` | 复核真实 Android、iOS 冷启动报告中的主线程上限。 |
| `test_memory_profiler` | 移除返回模拟内存变化的采样器。 |
| `test_performance_analysis` | 用已归档的 SDK 预算与实测回执替换模拟统计输出。 |
| `property_ffi_overhead_consistency` | 移除固定休眠且无实际 FFI 调用的属性。 |
| `property_file_operation_throughput` | 移除固定休眠换算吞吐的属性，保留实际字节传输合同。 |
| `property_memory_usage_bounds` | 移除依据模拟分配结果判定内存泄漏的属性。 |

### 旧测试调度器和辅助用例

| 原用例 | 迁移结果 |
| --- | --- |
| `test_comprehensive_test_runner` | Cargo 正常退出且逐项出现预期的通过回执才算成功。 |
| `test_cross_platform_only` | 用 Cargo 测试名称过滤执行 SDK 与绑定合同。 |
| `test_performance_only` | 用 Cargo 测试名称过滤复核设备基线。 |
| `test_integration_only` | 用 Cargo 测试名称过滤执行本机 MP 服务合同。 |
| `test_utils_generate_test_data` | SDK 文件合同自带内容夹具。移除只验证旧调度器生成器的用例。 |
| `test_utils_generate_random_test_data` | SQLite 重开和分片合同使用自身的固定数据。退役旧调度器随机数据辅助函数。 |
| `test_utils_test_timer` | Cargo 报告运行时间。退役固定休眠计时器自测。 |
| `test_presets_quick_config` | 退役旧模拟测试的快速模式参数。 |
| `test_presets_ci_config` | 退役 JUnit 输出与模拟运行次数预设。入口采用 Cargo 测试结果。 |
| `test_presets_performance_focused` | 退役模拟文件上限和运行模式。 |
| `test_presets_production_performance` | 退役模拟生产阈值。移动主线程上限由 F6 11.2 实测基线定义。 |
| `test_presets_development_performance` | 退役模拟开发阈值。 |
| `test_presets_integration_focused` | 退役旧后端 URL 和超时预设。当前服务合同使用固定的本机夹具。 |

真实移动、Harmony 和浏览器界面验收由 F7 跟踪。性能复核读取的是已归档的数据，每个平台的重新测量仍沿用对应的设备测试命令。 [F7 验收项](../../../openspec/changes/f7-host-integration-harmony/tasks.md) [设备性能基线](../../perf-baseline.json)
