# F6 IM SDK 运行时描述符减重

Android API 21 的 ARM64 IM＋群组库从 **18,700,936** 降至 **17,312,392 字节**，减少 **1,388,544 字节（约 7.42%）**。1,031 个动态导出、UDL、动态依赖及 16 KiB LOAD 对齐一致。减重发生在 `.rodata`，`.text` 保持 10,628,144 字节。 [实测回执](../gates/evidence/f6-reflection-descriptor-20261206/receipt.json)

原生 `ImClient.history` 和 WASM 历史消息使用精简的 ProtoJSON 反射描述符。完整的 `PROTOCOL_DESCRIPTOR_SET` 继续包含源码位置和注释。两个版本使用同一个 `protoc`、编译入口和导入路径。Rust 类型仍由完整描述符生成。 [绑定契约](../detailed-design/sdk/bindings.md)

对照测试确认旧运行时描述符仍带 `SourceCodeInfo`。新运行时描述符为 617,106 字节，完整描述符为 2,008,040 字节。移除这些信息后的定义逐项相等，同时保留旧客户端的字段编号、坐标和位置长度。12 项协议测试均通过，并纳入 IM G2 工作流。

原生绑定库通过 162 项测试，其中历史消息使用精确的 64 位位置及消息 ID。Chrome 运行编译后的 WASM 用例，核对完整历史页内的文件类型、MIME 类型和以字符串保留的超大整数。WASM 本机链接使用仓库提供的 LLVM 配置。浏览器通过 Playwright 打开测试运行器的本机页面。

带动画的 ARM64 发布 AAR 内库减至 17,408,320 字节，签名测试 APK 使用同一份库。两份制品的生成 Kotlin 绑定、UDL 和 1,069 个动态导出一致。API 34 模拟器上的两个宿主经本机 Auth 和 Wire2 在线互发两条、断线补齐五条，读取历史并核对 PostgreSQL 连续位置 1–7。
