# F6 平台 SDK Foundation 研发快照

## 2026-11-28 · 初始化与宿主签名密钥

- Rust `MpSdkBuilder::build` 以解析后的存储根预留实例。同一 Host Key、平台 origin、签名密钥及执行器配置复用同一 `Arc`。不同配置占用同一根返回 `AlreadyInitialized`（9021）。已释放实例的根可重新取得。
- 原生使用每实例 Tokio runtime，最多四线程，或者注入宿主的 `Handle`。浏览器以独立数据库名为实例存储标识。平台 IM 换凭据和 Foundation 共享 HTTPS origin 与本地回环例外的校验规则。
- RED 分别观察到尚未实现的构建与执行器桩、存储根别名导致实例不一致、口令原始缓冲区仍有字节。GREEN 验证五路并发、零 HTTP 请求、零存储写入、跨环境独立实例、宿主运行时继续可用及 43 字节原始口令全部清零。
- 最小原生 SDK 库及集成测试通过 264 项，带 IM 的 SDK 库及目标合同通过 1062 项，UniFFI 库通过 145 项。WASM `im,management-dev` 编译、OpenSpec 严格验证、详细设计引用、生成物和迁移锁检查通过。
- F6 4.2 已完成。4.1 的平台 HTTP 客户端、存储工厂、模块配置和宿主端口待接入。4.3 就绪事件和 4.4 应用会话仍是平台 `AppSession.im()` 的前置任务。
- Rust 调用见 [Foundation 接入示例](../detailed-design/sdk/mp-sdk-core.md#rust-foundation-接入示例)。

## 2026-11-28 · 小程序命名空间与 KV

- 应用 ID 统一使用 `mp_app_` 加规范 Crockford UUID。构造命名空间时拒绝别名、路径穿越、跨实体前缀和非法数字编码。应用 ID 可安全用于 KV 前缀、文件目录、IM 域和凭据键。
- `AppKv` 复用既有 KV envelope、TTL 和删除逻辑。内存存储合同对同实例两 app、两个隔离实例的同 app 及旧数值 app 使用同一个业务键，检查各自写入、读取、删除与过期结果。
- RED 分别触发命名空间构造和 KV view 的未实现桩。应用会话、凭据与 IM 持久化仍需接入，4.5 保持进行中。
- 最小 SDK 库与集成测试通过 266 项，带 IM 的 SDK 库及目标合同通过 1066 项，内核测试与文档示例通过 14 项。WASM 核心、OpenSpec 及详细设计引用检查通过。
