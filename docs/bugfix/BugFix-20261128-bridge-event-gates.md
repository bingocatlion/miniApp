# BF-20261128-41 桥事件缺少 feature 和能力检查

签名 HTTP 合同给应用发放了 `media` 与 `animation` 能力。默认 SDK 的 `animation` feature 未启用，`MPMedia.animationLoad` 仍返回了 `details.reason=not_implemented`。旧分派把 `MPUpdate` 之外的所有模块合并成一个占位失败。

Rust 一次性调用与宿主订阅共用生成事件表。先验证信封和票据，再检查已编译的 feature 与该票据的审核能力。未编译返回 9012 `not_compiled`，能力缺失返回 3004，通过校验而暂无处理器返回 9012 `not_implemented`。握手通过票据和编译 feature 门控。Web 构建拒绝原生专用的 P2P 事件。

签名 HTTP 夹具比较了所有 77 个待实现事件的完整失败体，并覆盖无效票据、超限、短事件名、未获授权订阅及动画附加能力。最小、默认和扩展构建分别通过 13 项。真实 Chrome 使用生成的 WASM 验证三类失败及原有启动流程。
