# BF-20261204-WEB-80 静态包的第三方许可清单

先前的静态包携带应用 GPL 文本、UUID 文本和简明归属，但无法从产物直接查看实际打包的 npm 依赖及其许可全文。独立构建回归首先复现缺少清单文件。

启用 Vite 的按打包模块生成清单能力。Astryx Core 和 StyleX 的 npm 压缩包只提供 MIT 标识，后置构建步骤为记录中的确切版本补入对应上游许可证。静态验收服务开放该清单，其余静态文件访问规则继续由现有范围控制。 [Vite 构建选项](https://vite.dev/config/build-options.html#build-license) [Astryx v0.7.16](https://github.com/meta/astryx/blob/v0.7.16/LICENSE) [StyleX 0.19.2](https://github.com/meta/stylex/blob/0.19.2/LICENSE)

回归从可清理的目录独立构建，检查许可证正文、静态 JSON 读取、GPL 及 UUID 文件，并扫描 HTML、脚本、样式和预编译 WASM 的 Telegram 已知运行特征。冻结 WASM 的 Rust 依赖清单和源码匹配仍按 SDK 交付。 [分发验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-distribution.json)
