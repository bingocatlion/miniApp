# F6 IM 原生绑定声明拆分

IM 独有的 UniFFI 声明已移入 `api_im.udl`。Cargo 按当前特性组合生成一份完整接口，纯宿主继续保留平台入口和媒体适配，启用 IM 时继续提供现有原生会话接口。Apple 打包脚本按本次 Cargo 构建回执取得 UDL，各切片接口一致后生成 Swift。 [验收回执](../gates/evidence/f6-local-im-udl-split/receipt.json)

- 拆分前隔离测试发现 `ImClient` 位于共享源文件，拆分后 16 项过滤测试通过。64 种特性组合的接口声明与拆分前一致。
- 纯宿主、宿主加 IM、IM 加动画、宿主加 IM/P2P/动画四种配置生成的 Swift、C 头文件和 Kotlin 均逐字节一致。
- 无 IM 构建通过 19 项 UDL 单测和 4 项原生宿主合同，IM/P2P 构建通过 20 项 UDL 单测和 4 项原生宿主合同。Apple 脚本接口选择与切片漂移拒绝用例通过。
- Xcode 27.2 对默认 iOS 12.0 和显式 iOS 16.0 部署目标分别完成 XCFramework 打包，均包含 macOS ARM64、iOS ARM64 和双架构 iOS 模拟器切片并通过原生管理路径扫描。Swift 在 iOS 16.0 模拟器目标通过类型检查，在 macOS 实际链接并读取 SDK 版本 `0.1.0`。

本轮完成 F6 7.2 的声明拆分部分，F6 总进度仍为 47/73 项。IM 构建中的 `SdkClient` 和 `create_client` 仍由 7.2 跟踪迁移。 [接入说明](../detailed-design/sdk/bindings.md#22-udl_filter-推广)
