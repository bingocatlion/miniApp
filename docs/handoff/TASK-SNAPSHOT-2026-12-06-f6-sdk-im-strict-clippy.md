# F6 IM 宿主 SDK 严格 Clippy

启用 `im,im-group,p2p,animation` 时，Rust 1.96.0 初次报告 72 条严格 lint 诊断。群聊 CDN 令牌解析有一处总在首次命中后返回的循环。改为先尝试 Base64URL，再尝试标准 Base64，保留对原始文件 ID 和下载地址的处理。

整理传输错误转换、同步和消息存储的排序、协议应答解构及类型别名。WASM 对原生传输类型的编译边界、P2P 公共事件字段和 CDN 令牌返回格式按原合约保留。CI 在默认配置之外执行 `cargo clippy --locked -p mp-sdk-core --lib --features im,im-group,p2p,animation -- -D warnings`。

本机默认和 IM 配置的严格检查均通过。原生库通过 1,158 项，7 项既有忽略。文件队列、P2P 发现和邮箱的三个集成目标通过 56 项。启用 IM 的 WASM 宿主编译通过且无警告。工作流和静态门禁共通过 16 项。F6 1.5 的完整四目标检查与远端验收继续跟踪。

[工作流](../../.github/workflows/sdk.yml) · [阶段回执](../gates/evidence/f6-sdk-im-strict-clippy-20261206/receipt.json)
