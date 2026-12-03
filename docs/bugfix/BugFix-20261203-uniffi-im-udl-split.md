# UniFFI 的 IM 声明及 Apple 构建接口

共享 UDL 原先同时定义宿主和 IM 的独有类型。iOS 脚本将原始 UDL 交给生成器，XCFramework 脚本则在多个历史 Cargo 构建目录中按时间选择 UDL。切换 IM、P2P 或其他特性时，Swift 接口可能和当前原生库不匹配。

IM 独有声明迁入 `api_im.udl`。Cargo 分别检查两份源文件的特性标记，为当前构建生成一个 `OUT_DIR/api.udl`。两条 Apple 构建入口从 Cargo 本次回执定位该文件，验证所有参与生成的切片使用同一接口。模拟两份切片回执的选择测试确认正确文件被使用，接口漂移会中止 Swift 生成。

64 种特性组合的声明集一致，4 种构建的 Swift、C 头文件及 Kotlin 逐字节一致。原生纯宿主和 IM/P2P 的绑定回归均通过。 [阶段验收回执](../gates/evidence/f6-local-im-udl-split/receipt.json)

Xcode 27.2 上的 Rust 目标与 C 依赖统一使用部署目标，XCFramework 脚本默认值与 Swift 包的 iOS 12.0 一致。构建验收覆盖该默认值和显式指定的 iOS 16.0。
