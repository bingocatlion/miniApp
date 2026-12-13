# BF-20261202-WEB-07：同设备多标签争用 Auth 与 Wire2

设备密钥初始化已经使用 Web Locks，但登录后的 Auth/Wire2 没有标签所有者。第二个页面可同时发起同设备的认证和消息连接，持久队列也可能被两个执行者读取。

## 修复边界

新增 `BrowserSessionOwner` 与 `browserSessionLease`，在任何 Auth 注册/挑战之前以 `mp-im-active-device-v1:{deviceId}` 取得 `exclusive + ifAvailable` 租约。成功后持有至退出或页面关闭；占用时立即显示可操作提示，不发 Auth 注册请求、不偷锁、不在页面之间传递密码或会话令牌。

App 负责先关闭 IM，再成功撤销 Auth，最后释放租约。登录失败释放；组件结束使延迟到达的租约/认证结果失效并等候在途认证。单页重复登录与正在释放时的新登录分别拒绝，防止旧清理清掉新租约。

## TDD 与证据

- Web Lock 持有/释放、占用拒绝从显式未实现桩及错误成功结果 RED 到 GREEN。
- 生命周期先复现失败认证不释放、组件结束后仍认证、同页并发认证及释放途中重开；各自修复后完整前端回归。
- UI 委托认证先复现回调未调用，再接入 owner；原有直接身份宿主测试保留。
- 真实双标签用例最初无法得到占用提示；接线后占用提示与零 Auth 注册成立。测试另外误计 Vite 路径 `/` 的热更新连接，经路径证据修正为只计 `/ws/integrated`，不改变零 IM 连接及正常退出后允许登录的断言。
- 关闭标签的测试不能用已被销毁页面的 Playwright WebSocket 等待器作为完成信号；该等待器会报 Target closed。改以 `page.close()` 完成且 `isClosed()` 为真作为关闭证据，再验证另一页真实复登，保留关闭与恢复的业务断言。

此策略是同设备单活动标签，不提供多标签同时在线的消息代理。完整 OTP/注册、撤销边界及其余任务仍按 OpenSpec 验收。

最终回归：前端 94/94；真实多标签 3 例及旧发件箱/生命周期 3 例共 6/6；TypeScript、生产构建与 OpenSpec 严格校验通过。回执 `openspec/changes/standalone-web-im/evidence/local-browser-tabs.json` 保留当前源文件摘要、暂停前相同的 WASM 摘要、固定二进制及清理检查。
