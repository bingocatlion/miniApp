# iOS 宿主私聊演示

对应 F7 12.1 的 iOS 阶段。应用获取启动票据，通过 `MpSdk.bindApp` 绑定宿主账号，再通过 `AppSession.im()` 连接真实网关。界面通过 `MPUpdate.watch` 显示连接状态，使用 SDK 历史和订阅按完整的 Wire2 会话序号合并消息。

## 本机构建

使用完整 Xcode、iOS 16 及以上模拟器或设备和 XcodeGen。先根据 SDK 构建说明准备同一次构建产生的 Swift 源文件与 `MpSdk.xcframework`，两个产物须同时提供 `host` 和 `im` 接口。

```sh
xcodegen generate --spec examples/host-demo/ios/project.yml
open examples/host-demo/ios/MiniAppHostImDemo.xcodeproj
```

运行 `MiniAppHostImDemo` scheme。使用已发布的演示小程序、iOS 宿主绑定和 `im.session` 授权。用应用的文件选择器导入仓库外的本机配置。

| JSON 字段 | 用途 |
| --- | --- |
| `app_id` | 演示小程序的发布引用 |
| `wire_app_ref` | Wire2 应用引用 |
| `origin` | 本机分发和 Auth 来源 |
| `host_key`、`host_secret` | 本机宿主凭据 |
| `host_user_token` | 此设备绑定账号的短期宿主用户令牌 |
| `device_id` | 本机演示设备号 |
| `signer_seed`、`noise_key` | 分别为 32 个字节组成的数组 |
| `im_user_id` | 此账号的 IM ID，以十进制字符串表示 |

当前 Swift 绑定未暴露 `ImClient.userId()`，演示使用本机预置的账号 ID 组成会话。服务端校验当前账号的实际权限。

## 私聊验证

1. 两端分别导入演示配置，等待连接状态变为「在线」。
2. 各自输入对方的账号 ID，打开会话并发送消息。收件方应在消息列表收到对应提交记录。
3. 一端断开连接，另一端连续发送。重新连接后核对补齐顺序，再读取历史并检查列表去重。
4. 点击「关闭宿主会话」，验证连接状态和消息清空。

会话 ID 的本地检查可在 macOS 执行。

```sh
swiftc examples/host-demo/ios/Sources/PrivateConversation.swift \
  examples/host-demo/ios/Tests/PrivateConversationTests.swift -o /tmp/mp-private-conversation-tests
/tmp/mp-private-conversation-tests
```

要复验演示适配器，请按 SDK 私聊合同生成 Swift 源文件和静态库。将合同构建命令的 Swift 探针源替换为以下三个源文件，再用得到的可执行文件运行原合同。

```text
examples/host-demo/ios/Sources/UUIDv7.swift
examples/host-demo/ios/Sources/HostImSession.swift
examples/host-demo/ios/Tests/HostImDemoProbe.swift
```

复验会通过适配器绑定两份真实宿主授权，验证双向收发、断线后的五条消息补齐、历史位置以及退出后旧会话失效。就绪订阅的桥请求 ID 和发件箱消息 ID 均使用 UUIDv7。 [Swift 私聊实库合同](../../../docs/detailed-design/sdk/bindings.md#swift-私聊实库合同)

## 当前验证

- iOS 模拟器目标的 Swift 源码通过 Xcode 27.2 类型检查。
- macOS 上使用同一适配器与本机 PostgreSQL 17、Auth、Wire2 WSS 完成双向收发、离线补齐和历史校验。回执为 `BOUND_SWIFT_IM_PASS hosts=2 online=2 offline=5 history=5`。
- iOS 应用的安装和界面收发待配套的 `host,im` 模拟器库验证。iOS DiminaKit 本地包启动由 F7 3.3 跟踪。
