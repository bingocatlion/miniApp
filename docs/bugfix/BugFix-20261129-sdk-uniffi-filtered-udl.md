# BF-20261129-87 从过滤后的 UDL 生成原生绑定

Cargo 将按 feature 过滤的 `api.udl` 写入 `OUT_DIR`。UniFFI 0.28 的源文件生成接口要求 UDL 位于 crate 根目录下一层。生成器也曾在 UDL 模式读取完整 Cargo 元数据，离线时会因本机没有其他平台的依赖而失败。

UDL 模式保留已有 crate 内路径。对外部 UDL 使用临时 crate 布局和现有 `uniffi.toml`，再生成 Swift 和 Kotlin。动态库生成模式继续使用 Cargo 元数据。原生宿主的生成回归用例在离线模式读取过滤后的 UDL 并检查四个入口。
