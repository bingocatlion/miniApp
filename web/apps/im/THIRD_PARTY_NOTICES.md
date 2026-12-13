# 第三方声明

## tweb

输入选择可视区和文件粘贴逻辑来自 tweb，按 GPL-3.0-only 分发。仓库的来源表注明上游路径、本机快照的文件摘要及适配说明。 [tweb 上游](https://github.com/morethanwords/tweb) [移植来源](third_party/tweb/SOURCES.md)

## uuid

`uuid` 11.1.0 用于生成发件箱要求的 UUIDv7 客户端消息 ID，按 MIT License 分发。上游：<https://github.com/uuidjs/uuid>。许可证副本见 `third_party/uuid/LICENSE`，静态产物附带 `UUID-LICENSE`。

## Astryx

`@astryxdesign/core` 与 `@astryxdesign/theme-neutral` 0.7.16 按 MIT License 分发。源码包保留组件与主题的许可证原文。 [Astryx v0.7.16](https://github.com/meta/astryx/blob/v0.7.16/LICENSE) [组件许可证](third_party/astryx/LICENSE) [主题许可证](third_party/astryx/theme-neutral-LICENSE)

## StyleX

`@stylexjs/stylex` 0.19.2 按 MIT License 分发。源码包的副本来自该发布对应的提交 `d7e6174c5384c64b87bc5fde1f57eedd7c11c5aa`。 [StyleX 0.19.2](https://github.com/meta/stylex/blob/0.19.2/LICENSE) [许可证副本](third_party/stylex/LICENSE)

## React

`react` 与 `react-dom` 19.3.1 按 MIT License 分发。上游：<https://github.com/facebook/react>。

浏览器依赖的版本与许可文本由静态构建写入 `dist/THIRD_PARTY_LICENSES.json`。静态包同时保留预编译 SDK 的许可证和与二进制 SHA-256 绑定的 Rust 依赖清单。完整 Rust 对应源码仍待确认。 [SDK 许可清单的核对方法](third_party/sdk-wasm/README.md)
