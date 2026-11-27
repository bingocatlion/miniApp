# F6 平台 SDK Foundation 研发快照

## 2026-11-28 · 初始化与宿主签名密钥

- Rust `MpSdkBuilder::build` 以解析后的存储根预留实例。同一 Host Key、平台 origin、签名密钥及执行器配置复用同一 `Arc`。不同配置占用同一根返回 `AlreadyInitialized`（9021）。已释放实例的根可重新取得。
- 原生使用每实例 Tokio runtime，最多四线程，或者注入宿主的 `Handle`。浏览器以独立数据库名为实例存储标识。平台 IM 换凭据和 Foundation 共享 HTTPS origin 与本地回环例外的校验规则。
- RED 分别观察到尚未实现的构建与执行器桩、存储根别名导致实例不一致、口令原始缓冲区仍有字节。GREEN 验证五路并发、零 HTTP 请求、零存储写入、跨环境独立实例、宿主运行时继续可用及 43 字节原始口令全部清零。
- 最小原生 SDK 库及集成测试通过 264 项，带 IM 的 SDK 库及目标合同通过 1062 项，UniFFI 库通过 145 项。WASM `im,management-dev` 编译、OpenSpec 严格验证、详细设计引用、生成物和迁移锁检查通过。
- F6 4.2 已完成。4.1 的平台 HTTP 客户端、存储工厂、模块配置和宿主端口待接入。4.3 就绪事件和 4.4 应用会话仍是平台 `AppSession.im()` 的前置任务。
- Rust 调用见 [Foundation 接入示例](../detailed-design/sdk/mp-sdk-core.md#rust-foundation-接入示例)。
