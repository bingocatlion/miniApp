# Web 通话运行时续期与退场

浏览器已具备设备信令和 TURN 媒体。中继端点登记是短期租约，通话事件可能同时经在线和离线路径到达。账号关闭或同设备重连时，旧登记、媒体和迟到的 SDK 句柄需要一起退役。

将通话端口绑定到当前认证连接。先订阅再登记，续期后释放旧句柄。只有宿主处理成功的邮箱项才从原批次确认。重连时立即关闭媒体并撤销原连接的端点，退休后返回的句柄直接释放。

假时钟用例验证续期和清理，Chromium 及 Playwright WebKit 通过该端口创建真实 TURN 媒体。正式界面、设备加密和新版 WASM 联验继续跟踪。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-runtime-link.json)
