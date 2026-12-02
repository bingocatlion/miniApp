# F6 Web 宿主原生账号登录界面

受信 Web 宿主通过 `createNativeAppBinder(sdk)` 将原生登录接入应用绑定。它先用原票据调用 SDK，收到 9011 后展示宿主弹窗，认证成功后重试。票据拒绝原样返回。宿主针对同一 SDK 复用同一绑定入口，由该入口串行处理绑定请求。现有匿名启动仍可使用 `startMiniProgram`。 [宿主接口与示例](../detailed-design/sdk/bindings.md#web-原生账号)

弹窗支持注册、口令及验证码登录，按浏览器语言展示中英文。Auth 返回 1104 时切换到验证码模式并清除口令。发码限流 1005 会提示稍后重试。取消时立即关闭弹窗并清除表单，待提交请求结束后再释放绑定队列。如果 Auth 已接受认证结果，先登出并撤销设备会话，再返回 9003。 [宿主实现](../../sdk/platforms/web/src/nativeAccount.ts)

Chrome 与 WebKit 的真实合同使用本地 `mp-server`、Docker PostgreSQL 17 和 Redis。两个浏览器都通过默认弹窗完成邮件验证码注册、口令登录、1104 后切换验证码及应用绑定。隔离数据库分别确认一条原生账号、两条已消费验证码、六份已撤销设备会话和解绑设备。浏览器回归还验证无效票据直接返回 1302，并验证取消后收到迟到的登录成功结果会触发退出。Web 常规测试共 13 项，Chrome 浏览器合同共 8 项。 [浏览器合同](../../sdk/platforms/web/browser/native-account-contract.mjs) [本地运行说明](../../sdk/platforms/web/README.md#本地验收)

F6 4.7 继续跟踪其他原生宿主界面、语言绑定和移动端设备验收。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
