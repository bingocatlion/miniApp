# 控制台 WASM 发布构建恢复体积预算

现有发布脚本对 wasm-bindgen 生成的产物执行 `wasm-opt -Oz`。完整目录在默认 Rust Release 配置下生成的开发者 WASM 为 422,572 gzip 字节，超过 380,000 字节上限。路由检查通过，脚本以状态 1 退出并保留报告。

发布脚本在 Cargo 阶段启用 `opt-level=z`、fat LTO 和单个 codegen unit，随后沿用 Binaryen、gzip 和路由检查。三份制品分别为 338,732、290,355、274,197 gzip 字节。Chrome 回环合同验证三面的目录方法、独立凭据、公开请求不带凭据，以及跨面路由拒绝。 [构建矩阵](../detailed-design/sdk/console-sdk.md#9-构建矩阵)
