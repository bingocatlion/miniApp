# 浏览器会话与标签协调

当前采用同一持久设备单活动标签。其他标签可打开登录页，但必须在原页面退出或关闭后再登录，不会启动第二份 Auth/Wire2 会话。这不是多个在线标签共享消息视图的代理。

## 接口和依赖

- `acquireBrowserSessionLease(deviceId, locks?)`：使用同源 Web Locks，`exclusive + ifAvailable`。成功返回 `BrowserSessionLease`，占用立即拒绝，不排队、不偷取。
- `lease.release()`：等候锁回调真正结束，可重复调用。浏览器关闭页面时自动释放它所属的锁。
- `BrowserSessionOwner.authenticate(deviceId, authenticate)`：先取得租约再调用认证函数，成功保留租约；失败释放。一个 owner 不接受并发或已有会话时的再次认证。
- `owner.release()`：使正在获取/认证的旧调用失效，等候它结束，然后释放租约；重复结束合并，结束途中拒绝新的认证。

`App` 注入 `LoginScreen.authenticate`，保留 `onAuthenticated(session)` 原合同。身份宿主与共享 SDK 不依赖 Web Locks，不通过跨标签消息传递令牌、密码或私钥。

## 接入顺序示例

```ts
const owner = new BrowserSessionOwner();
const session = await owner.authenticate(identity.deviceId, () =>
  loginWithNativeAccount(host, identity, input));
await im.connect(session);

// 用户明确退出：关闭消息执行者，成功撤销凭据后才允许另一页开始认证。
await im.close();
await logoutNativeAccount(host, session.deviceSession);
await owner.release();
session.noisePrivateKey.fill(0);
```

若退出的 Auth 请求失败，通过原会话复核授权。Auth 确认已失效后释放租约。仍有效或无法确认时，在关闭的工作区之外显示重试，设备租约继续由原页面持有。React 组件结束时，先关闭 IM 再调用 `owner.release()`，延迟完成的登录不能重新显示会话。

应用在密码登录收到成功响应头、但缺少有效的账号回执时，先撤销签发时明确未绑定的原凭据，再释放租约。撤销结果不明时，「重试结束登录」沿用同一凭据继续核验，租约持有期间另一页的登录会在设备证明之前被拒绝。

浏览器在收到密码登录回执前关闭连接时，同源宿主可继续处理 Auth 的结果。宿主直接观察到连接提前关闭，且确认近期签发的同一未绑定凭据随后成功登录时，使用原凭据结束登录。同一宿主进程在请求或退出仍待确认时拒绝该设备的并发签发，完成后允许另一页取得新凭据。代理提前收完响应及不同宿主进程的恢复仍待验证。

关闭标签不等于调用 Auth logout；同账号可以用持久设备重新认证。切换原生账号仍须遵守 Auth 的退出旧绑定合同。租约不保存密码或令牌，刷新仍清除页面登录态；本地持久队列继续由 SDK 按账号/设备隔离。

## 验证

前端单测覆盖锁的持有/拒绝、失败释放、在途取消、重复认证和释放竞态。`scripts/browser-tabs.integration.test.mjs` 在同一浏览器上下文的两个真实标签中检查：占用时无额外 Auth 注册/IM socket，正常退出后可登录；直接关闭原页面后，可使用同一设备和账号复登。

该测试只计 `/ws/integrated` 的 IM 连接，Vite 的热更新 WebSocket 不属于消息协议。
