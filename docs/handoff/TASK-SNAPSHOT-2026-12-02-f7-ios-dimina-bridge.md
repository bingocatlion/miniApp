# F7 iOS Dimina 宿主桥

2026-12-02 完成 8.1 的一次性调用适配。iOS 27.2 模拟器通过真实 DiminaKit v1.8.0 容器调用 SDK，XCUITest 1 项通过。握手成功，票据与应用声明不符返回 1302，参数字段大小写违反合同返回 1001。拒绝回调保留请求 ID。JS SDK 24 项测试及类型检查通过。

DiminaKit 的按键读取接口经 `data.request` 传递请求。iOS 依据启动票据及其应用绑定判定一次性调用的权限。全局订阅入口未提供绑定票据，流式桥由完整容器验收继续跟踪。

[验收回执](../gates/evidence/f7-local-ios-dimina-bridge/receipt.json) · [宿主接入与复验](../../examples/host-demo/ios/README.md)

## 发布包启动

8.2 已在 iOS 27.2 模拟器通过。原生容器从回环分发夹具按别名安装发布包，收到本次启动票据，同时完成一次性桥握手。关闭胶囊后票据失效。下架拒绝均返回 9018，分别验证了本地包保留和卸载。

首次联调发现 DiminaKit v1.8.0 需要非空清单入口。修改分发夹具后 XCUITest 1 项通过。 [发布启动回执](../gates/evidence/f7-local-ios-published-launch/receipt.json)

正式分发已修复入口字段。在本机 PostgreSQL 通过全部 15 项清单合同。真实进程对同一发布包分别返回 iOS 入口和 Android 既有字段，包摘要一致。 [服务端回执](../gates/evidence/f7-local-ios-manifest-path-259298bc/receipt.json)

## 真实分发轮换

F7 11.4 的 iOS 和 Chrome 均通过。iOS Release XCUITest 先记录六天后到期的原凭据对应清单，随后把 SDK 签名请求交给真实分发服务完成轮换。Dimina 两次打开，轮换后原样回读新旧 URL 均为 200，版本及包摘要一致。Chrome 用同一服务复跑 BR-11 和 E-HOST-02，两项均通过。

[iOS 轮换与 Chrome 回归回执](../gates/evidence/f7-local-ios-manifest-rotation/receipt.json)

## 下架后离线复验

iOS 27.2 Release XCUITest 通过真实分发服务启动发布包，再读取真实 PostgreSQL 下架状态。服务端返回 `delisted/keep`，断开分发请求后仍显示 9018。两次拒绝期间无小程序视图及清单请求，原始上架状态已恢复。共用转发夹具的 BR-11 再次通过。11.3 尚待 Android 和 Harmony。 [iOS E-HOST-02 回执](../gates/evidence/f7-local-ios-delisted-offline/receipt.json)
