# Web 账号与其他设备

网页账号面板原有接口只检查当前设备。回归请求向同源身份宿主提交设备列表请求时收到 404，窄屏工作区也无法对另一设备发起退出。

Auth 通过现有设备凭据确认当前原生账号及宿主。列表按绑定设备读取，退出操作在事务内锁定当前及目标设备并比较目标绑定的完整版本。解绑和设备凭据族撤销共用当前设备退出的仓储方法。网页在确认退出前保留设备列表，收到结果或请求异常后刷新。旧绑定变化时需按新列表重新确认。

同源宿主保留公开字段并使用现有 Device 授权。Chromium 和 Playwright WebKit 通过键盘操作、取消后焦点恢复、微秒版本原样传递和当前设备授权保留的受控 HTTP 用例。真实 Auth HTTP 用受限 PostgreSQL 核对当前账号与宿主边界、目标设备会话撤销和旧版本不能退出重新登录的同一设备。当前设备退出、清理会话和重新绑定另一账号的原有用例也通过。 [设备验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-managed-devices.json)

同一静态客户端在 Chromium 与 WebKit 通过在线设备退出。目标页在本地 Auth 轮询暂停时收到真实 Wire2 关闭，恢复轮询后清理工作区。当前设备继续发送及接收已读回执，目标显式复登后找回历史。重放最初的退出请求返回 409。 [双设备 Wire2 回执](../../openspec/changes/standalone-web-im/evidence/local-web-managed-device-wire2.json)
