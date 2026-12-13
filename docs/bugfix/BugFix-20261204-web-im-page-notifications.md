# Web IM 已登录页面的桌面消息通知

原页面能够通过 Wire2 更新会话列表，但没有桌面通知入口。回归先复现「开启消息通知」按钮缺失，随后复现旧 SDK 更新没有可用的入站通知投影。

侧栏开关根据当前应用、账号和设备保存偏好。已授权且仍连接的后台页面显示通用标题，点击走现有资料和历史授权。冻结 SDK 的 JSON 回调带 64 位数字源文本，通知适配器从该文本保存原始精度。浏览器权限被拒绝、页面前台、消息已过期、自己的消息或重复事件均不会创建提示。销毁工作区时关闭提示并解除旧点击。

实测使用 `pnpm --filter @mp/im-web test:acceptance:notifications` 连接真实 Auth 和独立网关。Chromium 授予实际浏览器权限并发出 `show` 事件，测试模拟页面可见性与通知点击。WebKit 以受控浏览器边界检查群通知。关闭页面后的 Web Push 另有服务端订阅和送达流程。 [通知回执](../../openspec/changes/standalone-web-im/evidence/local-web-notifications.json)
